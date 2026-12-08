use super::LayoutMenu;
use crate::data::{FeedError, Reply};
use crate::services::{Revision, SaveOutcome, Storage, StoreKind, Versioned};
use crate::widget::{ChartLayoutMode, SavedLayout};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

fn layout(mode: ChartLayoutMode) -> SavedLayout {
    SavedLayout {
        mode,
        charts: Vec::new(),
        sizing: None,
        link_groups: None,
        tab_split: None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    document: String,
    version: u32,
    bookmark: Option<u32>,
}

impl Row {
    fn revision(&self) -> Revision {
        Revision(self.version.to_string())
    }

    fn versioned(&self) -> Versioned {
        Versioned::new(self.document.clone(), self.revision())
    }
}

/// The bookmark is host data, not part of the layout JSON.
struct Bookmarks {
    rows: Mutex<BTreeMap<String, Row>>,
    versioned: bool,
    offline: AtomicBool,
}

impl Bookmarks {
    fn new(versioned: bool) -> Self {
        let document = layout(ChartLayoutMode::TwoHorizontal).to_json().unwrap();
        let rows = [("A", 3, 10), ("C", 7, 42)].map(|(name, version, bookmark)| {
            (
                name.into(),
                Row {
                    document: document.clone(),
                    version,
                    bookmark: Some(bookmark),
                },
            )
        });
        Self {
            rows: Mutex::new(rows.into()),
            versioned,
            offline: AtomicBool::new(false),
        }
    }

    fn write(
        &self,
        source: Option<&str>,
        name: &str,
        document: String,
        expected: Option<Revision>,
    ) -> Result<SaveOutcome, FeedError> {
        let mut rows = self.rows.lock().unwrap();
        let current = rows.get(name);
        if self.versioned && current.map(Row::revision) != expected {
            return Ok(SaveOutcome::Conflict(current.map(Row::versioned)));
        }
        if self.offline.load(Ordering::Relaxed) {
            return Err(FeedError::Network("offline".into()));
        }
        let row = Row {
            document,
            version: current.map_or(1, |row| row.version + 1),
            bookmark: rows
                .get(source.unwrap_or(name))
                .and_then(|row| row.bookmark),
        };
        let revision = row.revision();
        rows.insert(name.into(), row);
        Ok(SaveOutcome::Saved(revision))
    }
}

impl Storage for Bookmarks {
    fn list(&self, _: StoreKind, reply: Reply<Vec<String>>) {
        reply.send(Ok(self.rows.lock().unwrap().keys().cloned().collect()));
    }
    fn load(&self, _: StoreKind, name: &str, reply: Reply<Option<String>>) {
        reply.send(Ok(self
            .rows
            .lock()
            .unwrap()
            .get(name)
            .map(|row| row.document.clone())));
    }
    fn load_versioned(&self, _: StoreKind, name: &str, reply: Reply<Option<Versioned>>) {
        if self.versioned {
            reply.send(Ok(self.rows.lock().unwrap().get(name).map(Row::versioned)));
        } else {
            reply.send(Err(FeedError::NotSupported));
        }
    }
    fn delete(&self, _: StoreKind, name: &str, reply: Reply<()>) {
        self.rows.lock().unwrap().remove(name);
        reply.send(Ok(()));
    }
    fn save(&self, _: StoreKind, name: &str, document: String, reply: Reply<()>) {
        assert!(!self.versioned);
        reply.send(self.write(None, name, document, None).map(drop));
    }
    fn save_renamed_layout(&self, source: &str, name: &str, document: String, reply: Reply<()>) {
        assert!(!self.versioned);
        assert_ne!(source, name);
        reply.send(self.write(Some(source), name, document, None).map(drop));
    }
    fn save_versioned(
        &self,
        _: StoreKind,
        name: &str,
        document: String,
        expected: Option<Revision>,
        reply: Reply<SaveOutcome>,
    ) {
        if self.versioned {
            reply.send(self.write(None, name, document, expected));
        } else {
            reply.send(Err(FeedError::NotSupported));
        }
    }
    fn save_renamed_layout_versioned(
        &self,
        source: &str,
        name: &str,
        document: String,
        expected: Option<Revision>,
        reply: Reply<SaveOutcome>,
    ) {
        assert_ne!(source, name);
        if self.versioned {
            reply.send(self.write(Some(source), name, document, expected));
        } else {
            reply.send(Err(FeedError::NotSupported));
        }
    }
}

#[test]
fn rename_copies_only_the_exact_sources_bookmark_and_writes_the_current_grid() {
    let ctx = egui::Context::default();
    use ChartLayoutMode::{Single, TwoHorizontal};
    for (versioned, read_source, mode) in [
        (false, false, Single),
        (false, true, TwoHorizontal),
        (true, true, TwoHorizontal),
        (true, true, Single),
    ] {
        let changed = layout(mode);
        let host = Arc::new(Bookmarks::new(versioned));
        let before = host.rows.lock().unwrap().clone();
        let mut menu = LayoutMenu::new();
        menu.set_storage(host.clone());
        if read_source {
            menu.open("A");
        } else {
            // No versioned load yet: the rename write itself must discover the plain fallback.
            menu.curr_layout = Some("A".into());
        }
        menu.poll(&ctx);
        menu.rename("B", &changed);
        assert_eq!(host.rows.lock().unwrap()["A"], before["A"]);
        // A queued open must see the destination even when the versioned write falls back.
        menu.open("B");
        assert_eq!(menu.poll(&ctx).unwrap().1.mode, changed.mode);
        {
            let rows = host.rows.lock().unwrap();
            assert_eq!(rows["B"].bookmark, before["A"].bookmark);
            assert_eq!(rows["C"], before["C"]);
            assert!(!rows.contains_key("A"));
        }
        menu.rename("B", &changed);
        menu.poll(&ctx);
        menu.save("Copy", &changed);
        menu.poll(&ctx);
        assert!(menu.take_error().is_none());
        let rows = host.rows.lock().unwrap();
        assert_eq!(rows["B"].bookmark, before["A"].bookmark);
        assert_eq!(rows["Copy"].bookmark, None, "Save as is not a rename");
    }
}

#[test]
fn rename_respects_the_destination_revision_and_preserves_both_names_on_failure() {
    let ctx = egui::Context::default();
    let changed = layout(ChartLayoutMode::Single);
    for (versioned, read_dest, stale, offline) in [
        (true, true, false, false),
        (true, false, false, false),
        (true, true, true, false),
        (true, true, false, true),
        (false, true, false, true),
    ] {
        let host = Arc::new(Bookmarks::new(versioned));
        let mut menu = LayoutMenu::new();
        menu.set_storage(host.clone());
        if read_dest {
            menu.open("C");
            menu.poll(&ctx);
        }
        menu.open("A");
        menu.poll(&ctx);
        if stale {
            host.rows.lock().unwrap().get_mut("C").unwrap().version += 1;
        }
        host.offline.store(offline, Ordering::Relaxed);
        let before = host.rows.lock().unwrap().clone();
        menu.rename("C", &changed);
        menu.poll(&ctx);
        if !read_dest || stale || offline {
            assert!(menu.take_error().is_some());
            assert_eq!(menu.curr_layout.as_deref(), Some("A"));
            assert_eq!(*host.rows.lock().unwrap(), before);
        } else {
            assert!(menu.take_error().is_none());
            assert_eq!(menu.curr_layout.as_deref(), Some("C"));
            // A subsequent ordinary save must use the destination revision returned by the rename.
            menu.save("C", &layout(ChartLayoutMode::Four));
            menu.poll(&ctx);
            assert!(menu.storage_conflict().is_none());
            let rows = host.rows.lock().unwrap();
            assert!(!rows.contains_key("A"));
            assert_eq!(rows["C"].bookmark, before["A"].bookmark);
            assert_eq!(rows["C"].version, before["C"].version + 2);
        }
    }
}

#[test]
fn a_versioned_store_without_rename_hooks_keeps_its_conflict_checks() {
    use crate::services::document::tests::Revised;
    let ctx = egui::Context::default();
    let host = Arc::new(Revised::default());
    let stored = layout(ChartLayoutMode::Single);
    let occupied = layout(ChartLayoutMode::Four).to_json().unwrap();
    host.put("A", &stored.to_json().unwrap());
    host.put("B", &occupied);
    let mut menu = LayoutMenu::new();
    menu.set_storage(host.clone());
    menu.open("A");
    menu.poll(&ctx);
    menu.rename("B", &stored);
    menu.poll(&ctx);
    assert!(menu.take_error().is_some());
    assert_eq!(host.get("B"), Some(occupied));
    assert_eq!(menu.curr_layout.as_deref(), Some("A"));
    menu.rename("Free", &stored);
    menu.poll(&ctx);
    assert_eq!(host.get("Free"), Some(stored.to_json().unwrap()));
    assert_eq!(host.get("A"), None);
}

#[test]
fn naming_a_layout_with_no_source_does_not_copy_or_delete_another_row() {
    let ctx = egui::Context::default();
    let host = Arc::new(Bookmarks::new(false));
    let sentinel = host.rows.lock().unwrap()["C"].clone();
    host.rows
        .lock()
        .unwrap()
        .insert(String::new(), sentinel.clone());
    let mut menu = LayoutMenu::new();
    menu.set_storage(host.clone());
    menu.poll(&ctx);
    menu.curr_layout = None;
    let first = layout(ChartLayoutMode::Single);
    menu.rename("First", &first);
    menu.poll(&ctx);
    assert!(menu.take_error().is_none());
    assert_eq!(menu.curr_layout.as_deref(), Some("First"));
    let rows = host.rows.lock().unwrap();
    assert_eq!(rows["First"].document, first.to_json().unwrap());
    assert_eq!(rows["First"].bookmark, None);
    assert_eq!(rows[""], sentinel);
}
