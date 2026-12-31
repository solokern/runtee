//! ESLint with its default formatter.

#![forbid(unsafe_code)]

use super::{Claim, Diagnostic, Line, Parser, Rank, Sink, tally::before};
use crate::{Location, Runner};

#[derive(Default)]
pub(super) struct Eslint {
    /// The path is printed once, above its problems.
    file: Option<String>,
}

impl Parser for Eslint {
    fn runner(&self) -> Runner {
        Runner::Eslint
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if line.indent() == 0 {
            // `✖ 6 problems (5 errors, 1 warning)`
            if text.starts_with('✖') && text.contains(" problem") {
                sink.sign();
                sink.state_warnings(before(text, " warning").unwrap_or(0));
                return Claim::Done;
            }
            // Only a guess, so others may still claim the line.
            self.file = text.starts_with('/').then(|| text.to_owned());
            return Claim::Pass;
        }
        let Some(file) = self
            .file
            .as_ref()
            .filter(|_| line.words.alarming || line.words.warns)
        else {
            return Claim::Pass;
        };
        match problem(file, text) {
            Some(Problem::Error(error)) => sink.report(error),
            // Counted by the last line.
            Some(Problem::Warning) => {}
            None => return Claim::Pass,
        }
        Claim::Done
    }
}

enum Problem {
    Error(Diagnostic),
    Warning,
}

/// `2:1  error  'foo' is not defined  no-undef`
fn problem(file: &str, text: &str) -> Option<Problem> {
    let (place, rest) = text.split_once(' ')?;
    let location = Location::parse(&format!("{file}:{place}")).filter(|l| l.column.is_some())?;
    let (severity, rest) = rest.trim_start().split_once(' ')?;
    if severity == "warning" {
        return Some(Problem::Warning);
    }
    let (message, rule) = rest.trim_start().rsplit_once("  ").unwrap_or((rest, ""));
    let (message, rule) = (message.trim(), rule.trim());
    let message = if rule.is_empty() {
        message.to_owned()
    } else {
        format!("{message} ({rule})")
    };
    let error = Diagnostic::new(Rank::Cause, &message).at(Some(location));
    (severity == "error").then_some(Problem::Error(error))
}
