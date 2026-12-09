//! Study readouts for host data windows and chart tooltips.

use super::{Chart, CursorDataPolicy, SeriesId};
use crate::chart::rendering::StudyValue;

/// What the data table reads of a visible added series: id, title, whether it lists its open,
/// high and low, bar revision and last bar (time in nanoseconds, open, high, low and close bits).
#[cfg(feature = "ui")]
pub(crate) type SeriesFingerprint = (usize, String, bool, u64, Option<(i64, [u64; 4])>);

/// What the data table writes its price cells with besides their values: the thousands
/// separator, the display format of the main series and of each visible added series, and each
/// host price formatter with the series or study it formats, `None` for the chart's.
#[cfg(feature = "ui")]
pub(crate) type TableFormat = (
    Option<char>,
    Vec<Option<crate::model::SeriesDisplayFormat>>,
    Vec<(Option<SeriesId>, TableFormatter)>,
);

/// A host price formatter in the data table's key, equal only to itself. The table holds it
/// while it shows the cells it wrote, so a formatter set after it is dropped cannot take its
/// address and pass for it.
#[cfg(feature = "ui")]
pub(crate) struct TableFormatter(std::sync::Arc<dyn crate::scales::PriceFormatter>);

#[cfg(feature = "ui")]
impl PartialEq for TableFormatter {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(feature = "ui")]
impl std::fmt::Debug for TableFormatter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TableFormatter")
    }
}

impl Chart {
    /// The table is current while this is unchanged: the history revision, a revision moved
    /// by edits of the last bar, study edits, host-fed study data, the instrument and the
    /// horizontal scale, and the decimals of its prices.
    #[cfg(feature = "ui")]
    pub(crate) fn data_table_revision(&self) -> (u64, u64, Option<u8>) {
        (
            self.state.revision(),
            self.readout_revision,
            self.readout_price_decimals(),
        )
    }

    /// What the table lists of each visible added series: its id, title, whether it lists its
    /// open, high and low, bar revision and last bar, which the revision leaves out. The table is
    /// current while this is unchanged too.
    #[cfg(feature = "ui")]
    pub(crate) fn data_table_series(&self) -> Vec<SeriesFingerprint> {
        self.price_series
            .iter()
            .filter(|item| item.visible)
            .map(|item| {
                let last = item.bars.last().map(|bar| {
                    (
                        bar.time.timestamp_nanos_opt().unwrap_or_default(),
                        [bar.open, bar.high, bar.low, bar.close].map(f64::to_bits),
                    )
                });
                (
                    item.id.0,
                    item.options.name.clone(),
                    item.options.chart_type.uses_ohlc(),
                    item.revision,
                    last,
                )
            })
            .collect()
    }

    /// What the table writes its price cells with besides their values, as [`TableFormat`]
    /// lists it. The table is current while this is unchanged too.
    #[cfg(feature = "ui")]
    pub(crate) fn data_table_format(&self) -> TableFormat {
        (
            self.config.thousands_sep,
            std::iter::once(SeriesId::MAIN)
                .chain(
                    self.price_series
                        .iter()
                        .filter(|item| item.visible)
                        .map(|item| item.id),
                )
                .map(|id| self.display_format(id))
                .collect(),
            self.price_formatter
                .iter()
                .map(|formatter| (None, formatter))
                .chain(
                    self.series_formatters
                        .iter()
                        .chain(&self.study_formatters)
                        .map(|(id, formatter)| (Some(*id), formatter)),
                )
                .map(|(id, formatter)| (id, TableFormatter(formatter.clone())))
                .collect(),
        )
    }

    /// Tells this chart from the others a host shows one data table over, through a restore of
    /// its saved state, which adds its studies again under new ids.
    #[cfg(feature = "ui")]
    pub(crate) fn data_table_identity(&self) -> u64 {
        self.data_table_identity
    }

    /// Takes the source preselection requested by a study menu's Add indicator action.
    /// Open the host indicator chooser with this source, then call `set_indicator_source`
    /// on the added study. The chart owns no chooser or account service.
    pub fn take_indicator_source_request(&mut self) -> Option<crate::studies::StudySource> {
        self.indicator_source_request.take()
    }

    /// Calls `read` with the bars the readouts describe: the drawn candles on a Heikin Ashi
    /// chart, else the rendered bars.
    fn with_readout_bars<R>(&self, read: impl FnOnce(&[crate::model::Bar]) -> R) -> R {
        if self.chart_type == crate::model::ChartType::Heikin && !self.state.data().is_empty() {
            read(
                &self
                    .heikin_ashi
                    .bars(&self.state.data().bars, self.state.revision()),
            )
        } else {
            read(self.state.shown())
        }
    }

    /// The bar the status line, tooltip and data window describe at a rendered index, with the
    /// close of the bar with a value before it: the drawn candle on a Heikin Ashi chart, whose
    /// change is measured between averaged closes, else the rendered bar.
    pub(crate) fn readout_bar_at(&self, index: usize) -> Option<(crate::model::Bar, Option<f64>)> {
        self.with_readout_bars(|bars| {
            let bar = bars.get(index)?.clone();
            Some((
                bar,
                crate::model::last_with_value(&bars[..index]).map(|bar| bar.close),
            ))
        })
    }

    /// The close of the last bar with a value before the trading date of the readout bar at
    /// `index`, among the bars [`readout_bar_at`](Self::readout_bar_at) reads, or `None` when
    /// that bar is missing or in the first session shown.
    pub(crate) fn readout_session_close(
        &self,
        index: usize,
        session: &crate::model::ExchangeSessionProvider,
    ) -> Option<f64> {
        self.with_readout_bars(|bars| {
            let date = session.trading_date(bars.get(index)?.time);
            let end = bars[..index].partition_point(|bar| session.trading_date(bar.time) < date);
            crate::model::last_with_value(&bars[..end]).map(|bar| bar.close)
        })
    }

    /// Whether `row` of the study `id` is a column of a volume study, whose value the data
    /// window's own volume row already shows. Its moving average is not.
    #[cfg(feature = "ui")]
    pub(crate) fn is_volume_column(&self, id: SeriesId, row: &StudyValue) -> bool {
        self.study_ids
            .iter()
            .zip(self.rendered_studies().indicators())
            .find(|(study, _)| **study == id)
            .is_some_and(|(_, study)| {
                let names = study.line_names();
                study.is_volume()
                    && (0..study.line_count()).any(|line| {
                        study.plot_style(line).plot_type == crate::studies::PlotType::Columns
                            && names.get(line) == Some(&row.plot)
                    })
            })
    }

    /// The first visible output with a value at a displayed bar index. Price-based charts
    /// read element study values, as the legend does. The output number is stable within
    /// the study and can be used by host alert services.
    pub fn indicator_value_at(&self, id: SeriesId, index: usize) -> Option<(usize, f64)> {
        let at = self.study_ids.iter().position(|study| *study == id)?;
        super::menu_value(
            self.rendered_studies().indicators().get(at)?.as_ref(),
            index,
        )
    }

    /// Formats a displayed study value with the presentation used by the chart.
    pub fn indicator_value_text(&self, id: SeriesId, value: f64) -> Option<String> {
        let at = self.study_ids.iter().position(|study| *study == id)?;
        Some(
            self.rendered_studies()
                .indicators()
                .get(at)?
                .format_value(value),
        )
    }

    /// Values of visible study plots, and of the readouts a study keeps for plots hidden from the
    /// chart ([`Indicator::legend_visible`](crate::studies::Indicator::legend_visible)), at a
    /// rendered bar index, with legend names and precision.
    /// Gaps remain `None`; price-based charts use studies calculated from element OHLC, and
    /// those that hide volume list no volume study.
    /// Call after [`Self::show`] to use refreshed studies.
    pub fn study_values_at(&self, index: usize) -> Vec<StudyValue> {
        self.study_rows_at(index)
            .into_iter()
            .map(|(_, row)| row)
            .collect()
    }

    /// [`Self::study_values_at`] with the id of each row's study.
    pub(crate) fn study_rows_at(&self, index: usize) -> Vec<(SeriesId, StudyValue)> {
        self.study_rows_at_with_policy(index, CursorDataPolicy::Visible)
    }

    /// Study readouts with stable ids and the host's cursor visibility policy.
    pub(super) fn study_rows_at_with_policy(
        &self,
        index: usize,
        policy: CursorDataPolicy,
    ) -> Vec<(SeriesId, StudyValue)> {
        if index >= self.state.shown().len() {
            return Vec::new();
        }
        let mut rows = Vec::new();
        for (&id, study) in self
            .study_ids
            .iter()
            .zip(self.rendered_studies().indicators())
            .filter(|(_, study)| {
                policy == CursorDataPolicy::IncludeHidden || self.shows_study(study.as_ref())
            })
            // A chart type that hides volume lists no volume rows.
            .filter(|(_, study)| self.chart_type.supports_volume() || !study.is_volume())
        {
            let names = study.line_names();
            let colors = study.colors();
            // Drawn plots, and the readouts a study lists for plots it keeps off the chart.
            for line in (0..study.line_count()).filter(|line| {
                policy == CursorDataPolicy::IncludeHidden
                    || study.plot_style(*line).visible
                    || study.legend_visible(*line)
            }) {
                let row = StudyValue {
                    formatted: study.plot_value(line, index).map(|value| {
                        let text = study.format_plot_value(line, value);
                        // Built-in prices group as in the legend; formatter text stays as written.
                        if study.value_format() == crate::scales::StudyFormat::Price
                            && self.study_formatter(id, study.value_format()).is_none()
                        {
                            crate::scales::group_thousands(
                                text,
                                self.config.thousands_sep.filter(|separator| {
                                    *separator != '.' && !separator.is_ascii_digit()
                                }),
                            )
                        } else {
                            text
                        }
                    }),
                    study: study.name().to_owned(),
                    format: study.value_format(),
                    plot: names.get(line).cloned().unwrap_or_default(),
                    value: study.plot_value(line, index),
                    precision: study
                        .precision()
                        .unwrap_or_else(|| match study.value_format() {
                            crate::scales::StudyFormat::Price => self
                                .instrument()
                                .and_then(crate::scales::instrument_price_precision)
                                .map_or(2, usize::from),
                            crate::scales::StudyFormat::Fixed(decimals) => decimals.min(12),
                            crate::scales::StudyFormat::Volume
                                if study
                                    .plot_value(line, index)
                                    .is_some_and(|value| value.abs() < 1_000.0) =>
                            {
                                0
                            }
                            _ => 2,
                        }),
                    color: colors.get(line).copied().unwrap_or(self.config.text_color),
                };
                rows.push((id, row));
            }
        }
        rows
    }

    /// The rows of the visible anchored VWAP drawings of the price pane at the shown bar `index`,
    /// one list per drawing with a line `shows` picks, in drawing order. Each row names the tool
    /// as its study and the line as its plot, in the line's colour without its opacity. The host
    /// price formatter a price study inherits writes its value; without one, the value has the
    /// drawing's precision, else the price scale's, else its own decimals.
    #[cfg(feature = "drawings")]
    pub(crate) fn drawing_rows_at(
        &self,
        index: usize,
        shows: impl Fn(&crate::drawings::VwapBandLine) -> bool + Copy,
    ) -> Vec<Vec<StudyValue>> {
        let bars = self.state.shown();
        if index >= bars.len() {
            return Vec::new();
        }
        let formatter = self.inherited_study_formatter(crate::scales::StudyFormat::Price);
        // Built-in labels write '.' as the decimal point, so '.' and digits group nothing.
        let separator = self
            .config
            .thousands_sep
            .filter(|separator| *separator != '.' && !separator.is_ascii_digit());
        self.drawings
            .drawings
            .iter()
            .filter(|drawing| {
                drawing.tool_type == crate::drawings::DrawingToolType::AnchoredVWAP
                    && drawing.pane.is_none()
                    && self.drawings.shows(drawing)
            })
            .map(|drawing| {
                let decimals = drawing
                    .vwap
                    .and_then(|config| config.precision)
                    .or(self.readout_price_decimals());
                drawing
                    .anchored_vwap_lines(
                        bars,
                        self.state.revision(),
                        self.drawing_executions(),
                        index,
                        shows,
                    )
                    .into_iter()
                    .map(|(plot, value, line)| {
                        let precision = decimals.map_or_else(
                            || value.map_or(2, crate::scales::price_decimals),
                            usize::from,
                        );
                        let [r, g, b, _] = line.color;
                        StudyValue {
                            formatted: value.map(|value| match &formatter {
                                Some(formatter) => formatter.format(value),
                                None => crate::scales::group_thousands(
                                    format!("{value:.precision$}"),
                                    separator,
                                ),
                            }),
                            study: drawing.tool_type.as_str().to_owned(),
                            plot,
                            value,
                            precision,
                            format: crate::scales::StudyFormat::Price,
                            color: egui::Color32::from_rgb(r, g, b),
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|rows| !rows.is_empty())
            .collect()
    }
}

#[cfg(all(test, feature = "studies"))]
mod tests {
    use super::*;
    use crate::model::{Bar, BarData, ChartType, ChartTypeParams};
    use crate::widget::test_frames::frame;

    #[test]
    fn menu_values_follow_displayed_elements() {
        let bars = [100.0, 130.0, 160.0]
            .into_iter()
            .enumerate()
            .map(|(index, close)| {
                Bar::from_value(
                    chrono::DateTime::UNIX_EPOCH + chrono::Duration::minutes(index as i64),
                    close,
                )
            })
            .collect();
        let mut chart = Chart::new(BarData::from_bars(bars));
        let id = chart.add_indicator(Box::new(crate::studies::SMA::new(3)));
        chart.set_chart_type(ChartType::Renko);
        chart.set_chart_type_params(ChartTypeParams {
            renko_brick_size: 10.0,
            ..Default::default()
        });
        frame(&egui::Context::default(), &mut chart, 0.0, vec![]);
        // Six rising bricks close at 110, 120, 130, 140, 150, 160. The third brick's
        // SMA(3) is (110+120+130)/3 = 120; the third source bar's SMA would be 130.
        assert_eq!(chart.indicator_value_at(id, 2), Some((0, 120.0)));
        assert_eq!(
            chart.indicator_value_text(id, 120.0).as_deref(),
            Some("120.00")
        );
        assert_eq!(chart.indicator_value_at(id, 0), None);
        // Bricks hide volume; a time-based chart lists its study.
        chart.set_chart_type(ChartType::Candles);
        frame(&egui::Context::default(), &mut chart, 0.1, vec![]);
        chart.set_volume_formatter(Some(std::sync::Arc::new(
            crate::scales::CustomPriceFormatter::new(|value| format!("{value:.0} lots")),
        )));
        let volume = chart
            .indicators()
            .find(|(_, study)| study.is_volume())
            .unwrap()
            .0;
        let values = chart.study_values_at(2);
        assert!(
            values
                .iter()
                .any(|row| row.study == "Volume" && row.formatted_value().ends_with(" lots"))
        );
        assert!(
            chart
                .indicator_value_text(volume, 25.0)
                .unwrap()
                .ends_with(" lots")
        );
    }

    /// The status line and the data window list an anchored VWAP of the price pane with the
    /// values its lines have at the bar they read, each line as its own switches say; a drawing
    /// saved before the switches lists none. Bars 98 and 99 each trade 1 at typical prices
    /// 320 / 3 and 340 / 3, so from bar 98 the VWAP at the last bar is 110 and the deviation
    /// 10 / 3: band 1's lines are at 113.33 and 106.67.
    #[cfg(feature = "ui")]
    #[test]
    fn anchored_vwap_lines_list_in_the_status_line_and_data_window() {
        use crate::drawings::{ChartPoint, Drawing, DrawingToolType, VwapConfig};
        use crate::ui::widget_bar::DataWindowInfo;
        use crate::widget::test_frames::shapes;
        use egui::{Color32, Shape};
        let mut quiet = VwapConfig::drawing_default();
        quiet.bands[0].lower.status_line = false;
        quiet.data_window = false;
        let all = [
            ("Anchored VWAP: VWAP", "110.00"),
            ("Anchored VWAP: Upper band 1", "113.33"),
            ("Anchored VWAP: Lower band 1", "106.67"),
        ];
        for (name, vwap, status, rows) in [
            (
                "new",
                Some(VwapConfig::drawing_default()),
                [true; 4],
                &all[..],
            ),
            ("quiet", Some(quiet), [true, true, true, false], &all[1..]),
            ("saved before", None, [false; 4], &[][..]),
        ] {
            let ctx = egui::Context::default();
            let mut chart = crate::widget::test_frames::chart(&[100.0], &[110.0, 120.0]);
            let mut drawing = Drawing::new(1, DrawingToolType::AnchoredVWAP);
            drawing.completed = true;
            drawing.color = [0, 150, 136, 128];
            drawing.chart_points = vec![ChartPoint::new(98.0, 110.0)];
            drawing.vwap = vwap.map(|config| VwapConfig {
                precision: Some(2),
                ..config
            });
            chart.drawings_mut().drawings.push(drawing);
            shapes(&ctx, &mut chart, 0.0, vec![]);
            let painted = shapes(&ctx, &mut chart, 0.1, vec![]);
            // The price axis tags the same values right of the plot.
            let plot = chart.last_rendered_price_rect;
            let texts: Vec<_> = painted
                .iter()
                .filter_map(|shape| match shape {
                    Shape::Text(text) if text.pos.x < plot.right() => {
                        Some((text.galley.text(), text.galley.job.sections[0].format.color))
                    }
                    _ => None,
                })
                .collect();
            for (text, shown) in ["Anchored VWAP", "110.00", "113.33", "106.67"]
                .into_iter()
                .zip(status)
            {
                assert_eq!(
                    texts.iter().any(|(painted, _)| *painted == text),
                    shown,
                    "{name}: status line {text}"
                );
            }
            assert!(
                texts
                    .iter()
                    .filter(|(text, _)| *text == "110.00")
                    .all(|(_, color)| *color == Color32::from_rgb(0, 150, 136))
            );
            let listed: Vec<_> = DataWindowInfo::from_chart(&chart)
                .studies
                .iter()
                .filter(|row| row.study == "Anchored VWAP")
                .map(|row| (row.label(), row.formatted_value()))
                .collect();
            let rows: Vec<_> = rows
                .iter()
                .map(|(label, value)| (label.to_string(), value.to_string()))
                .collect();
            assert_eq!(listed, rows, "{name}: data window");
        }
    }
}
