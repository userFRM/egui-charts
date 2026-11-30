//! The alert calls of a script, read when it compiles, so a study lists its alert conditions
//! before it runs.

use super::syntax::{Token, pieces};
use crate::ScriptError;
use crate::runtime::program::{AlertDecl, Span};
use ::rhai::AST;
use egui_charts::model::Alert;

/// Most alert names a script may declare.
pub(crate) const MAX_ALERTS: usize = 32;

/// Why a name is refused that is not read as written.
const NAMED: &str = "the name is a string in double quotes, without escapes";

/// Why a message is refused that is not read as written.
const WRITTEN: &str = "the message is a string in double quotes without escapes, or a raw string";

/// The names of `source`'s calls of `alert`, which compiled into `ast`, in order of first
/// appearance, each with the message a call of that name gives, or the first malformed call. A
/// script that defines a function named `alert` calls its own and declares none; `x.alert(...)`
/// is a method call and declares none.
pub(crate) fn declared(source: &str, ast: &AST) -> Result<Vec<AlertDecl>, ScriptError> {
    let mut alerts: Vec<AlertDecl> = Vec::new();
    if ast
        .iter_functions()
        .any(|function| function.name == "alert")
    {
        return Ok(alerts);
    }
    let tokens: Vec<_> = pieces(source)
        .into_iter()
        .filter_map(|(token, span, range)| Some((token?, span, range)))
        .collect();
    for (at, (token, ..)) in tokens.iter().enumerate() {
        let symbol = |at: usize, c: char| tokens.get(at).is_some_and(|t| t.0 == Token::Symbol(c));
        // A range `a..alert(...)` ends in a `.` too.
        let method = at > 1 && symbol(at - 1, '.') && !symbol(at - 2, '.');
        if *token != Token::Word("alert") || !symbol(at + 1, '(') || method {
            continue;
        }
        let refused = |at: usize, message: &str| {
            let span = tokens.get(at).map_or(Span::default(), |token| token.1);
            Err(ScriptError::at(message.to_owned(), span, None))
        };
        // Rhai unescapes a string only after a `\`, so the text written is the value passed.
        let name = match tokens.get(at + 2) {
            Some((Token::Text(text), _, range))
                if source[range.clone()].starts_with('"') && !text.contains('\\') =>
            {
                *text
            }
            _ => return refused(at + 2, NAMED),
        };
        if name.trim().is_empty() {
            return refused(at + 2, "the name is empty");
        }
        if symbol(at + 3, ')') {
            return refused(at + 3, "alert takes a name and a condition");
        }
        // A name such as `"a" + b` is no string written in the call.
        if !symbol(at + 3, ',') {
            return refused(at + 2, NAMED);
        }
        let seen = alerts.iter().position(|alert| alert.name == name);
        if seen.is_none() && alerts.len() == MAX_ALERTS {
            return refused(
                at + 2,
                &format!("a script declares at most {MAX_ALERTS} alerts"),
            );
        }
        // The condition ends at a `,` or the `)` of the call outside its own brackets. A bare
        // closure `|a, b| ...` as the condition, which fails at the call anyway, ends at its `,`.
        let mut end = at + 4;
        let mut depth = 0;
        while let Some((token, ..)) = tokens.get(end) {
            match token {
                Token::Symbol(')' | ']' | '}') if depth == 0 => break,
                Token::Symbol(',') if depth == 0 => break,
                Token::Symbol('(' | '[' | '{') => depth += 1,
                Token::Symbol(')' | ']' | '}') => depth -= 1,
                _ => {}
            }
            end += 1;
        }
        // Rhai takes a `,` before the `)` as no argument.
        let message = if symbol(end, ',') && !symbol(end + 1, ')') {
            let at = end + 1;
            // A raw string keeps every character as written.
            let message = match tokens.get(at) {
                Some((Token::Text(text), _, range))
                    if source[range.clone()].starts_with('#')
                        || (source[range.clone()].starts_with('"') && !text.contains('\\')) =>
                {
                    *text
                }
                _ => return refused(at, WRITTEN),
            };
            if symbol(at + 1, ',') && !symbol(at + 2, ')') {
                return refused(at + 1, "alert takes a name, a condition and a message");
            }
            // A message such as `"a" + b` is no string written in the call.
            if !symbol(at + 1, ')') && !symbol(at + 1, ',') {
                return refused(at, WRITTEN);
            }
            if message.trim().is_empty() {
                return refused(at, "the message is empty");
            }
            let most = Alert::MAX_MESSAGE_CHARS;
            if message.chars().count() > most {
                return refused(at, &format!("the message has at most {most} characters"));
            }
            Some((at, message))
        } else {
            None
        };
        match seen {
            Some(seen) => {
                let alert = &mut alerts[seen];
                match (&alert.message, message) {
                    (Some(kept), Some((at, message))) if kept != message => {
                        return refused(at, &format!("alert {name:?} already has another message"));
                    }
                    (None, Some((_, message))) => alert.message = Some(message.to_owned()),
                    _ => {}
                }
            }
            None => alerts.push(AlertDecl {
                name: name.to_owned(),
                message: message.map(|(_, message)| message.to_owned()),
            }),
        }
    }
    Ok(alerts)
}
