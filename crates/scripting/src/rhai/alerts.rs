//! The alert calls of a script, read when it compiles, so a study lists its alert conditions
//! before it runs.

use super::syntax::{Token, pieces};
use crate::ScriptError;
use crate::runtime::program::{AlertDecl, RAISED, RaiseFrequency, Span};
use ::rhai::AST;
use egui_charts::model::Alert;

/// Most alert names a script may declare.
pub(crate) const MAX_ALERTS: usize = 32;

/// Why a name is refused that is not read as written.
const NAMED: &str = "the name is a string in double quotes, without escapes";

/// Why a message is refused that is not read as written.
const WRITTEN: &str = "the message is a string in double quotes without escapes, or a raw string";

/// Why the frequency of a `raise_alert` call is refused.
pub(crate) const FREQUENCY: &str =
    "the frequency is \"all\", \"once_per_bar\" or \"once_per_bar_close\", written in the call";

/// The alert calls of `source`, which compiled into `ast`, by name in order of first appearance,
/// each with its default message, then [`RAISED`] with the frequency of the calls when it calls
/// `raise_alert` as a function and defines no function of that name, or the first malformed call.
/// The calls of `raise_alert` give one frequency, a call without one `"once_per_bar"`, because
/// they raise one condition, which an alert watches at one frequency. A declared alert may take the
/// name [`RAISED`], as scripts saved before `raise_alert` could, unless the script also raises. A
/// script that defines a function named `alert` calls its own and declares none; `x.alert(...)` is
/// a method call and declares none.
pub(crate) fn declared(source: &str, ast: &AST) -> Result<Vec<AlertDecl>, ScriptError> {
    let mut alerts: Vec<AlertDecl> = Vec::new();
    let defines = |name: &str| ast.iter_functions().any(|function| function.name == name);
    let tokens: Vec<_> = pieces(source)
        .into_iter()
        .filter_map(|(token, span, range)| Some((token?, span, range)))
        .collect();
    let symbol = |at: usize, c: char| tokens.get(at).is_some_and(|t| t.0 == Token::Symbol(c));
    // Whether the token at `at` calls `name` as a function, not as a method after a single `.`;
    // a range `a..name(...)` ends in a `.` too.
    let calls = |at: usize, name: &str| {
        let method = at > 1 && symbol(at - 1, '.') && !symbol(at - 2, '.');
        tokens[at].0 == Token::Word(name) && symbol(at + 1, '(') && !method
    };
    let refused = |at: usize, message: &str| {
        let span = tokens.get(at).map_or(Span::default(), |token| token.1);
        Err(ScriptError::at(message.to_owned(), span, None))
    };
    // The argument from `start` ends at a `,` or the `)` of the call outside its own brackets. A
    // bare closure `|a, b| ...` as the argument, which fails at the call anyway, ends at its `,`.
    let argument_end = |mut end: usize| {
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
        end
    };
    let declares = !defines("alert");
    let raises = !defines("raise_alert") && (0..tokens.len()).any(|at| calls(at, "raise_alert"));
    for at in (0..tokens.len()).filter(|&at| declares && calls(at, "alert")) {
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
        if raises && name == RAISED {
            return refused(
                at + 2,
                &format!("the name {RAISED:?} names the condition of raise_alert"),
            );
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
        let end = argument_end(at + 4);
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
                raised: None,
            }),
        }
    }
    let mut raised = None;
    for at in (0..tokens.len()).filter(|&at| raises && calls(at, "raise_alert")) {
        let end = argument_end(at + 2);
        // Rhai takes a `,` before the `)` as no argument; an error points at the call then.
        let (frequency, at) = if symbol(end, ',') && !symbol(end + 1, ')') {
            let at = end + 1;
            // A frequency such as `"all" + x` is no string written in the call.
            let frequency = match tokens.get(at) {
                Some((Token::Text(text), _, range))
                    if source[range.clone()].starts_with('"')
                        && !text.contains('\\')
                        && (symbol(at + 1, ')') || symbol(at + 1, ',')) =>
                {
                    RaiseFrequency::parse(text)
                }
                _ => None,
            };
            let Some(frequency) = frequency else {
                return refused(at, FREQUENCY);
            };
            if symbol(at + 1, ',') && !symbol(at + 2, ')') {
                return refused(at + 1, "raise_alert takes a message and a frequency");
            }
            (frequency, at)
        } else {
            (RaiseFrequency::OncePerBar, at)
        };
        match raised {
            Some(earlier) if earlier != frequency => {
                let earlier = RaiseFrequency::name(earlier);
                return refused(
                    at,
                    &format!(
                        "raise_alert calls give one frequency; an earlier call gives {earlier:?}"
                    ),
                );
            }
            _ => raised = Some(frequency),
        }
    }
    if let Some(frequency) = raised {
        alerts.push(AlertDecl {
            name: RAISED.to_owned(),
            message: None,
            raised: Some(frequency),
        });
    }
    Ok(alerts)
}
