//! The TypeScript compiler, plain and `--pretty`.

#![forbid(unsafe_code)]

use super::{Claim, Diagnostic, Line, Parser, Rank, Sink};
use crate::{Location, Runner};

#[derive(Default)]
pub(super) struct Tsc {
    /// The last error. Indented lines right after it say more.
    error: Option<Diagnostic>,
}

impl Parser for Tsc {
    fn runner(&self) -> Runner {
        Runner::Tsc
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        if let Some(error) = &mut self.error {
            if !line.text.is_empty() && line.indent() > 0 {
                error.add_detail(line.text);
                return Claim::Open;
            }
            self.close(sink);
            if line.text.is_empty() {
                return Claim::Done;
            }
        }
        self.error = line.words.alarming.then(|| parse(line.text)).flatten();
        if self.error.is_none() {
            return Claim::Pass;
        }
        sink.sign();
        Claim::Open
    }

    fn finish(&mut self, sink: &mut Sink) {
        self.close(sink);
    }
}

impl Tsc {
    fn close(&mut self, sink: &mut Sink) {
        if let Some(error) = self.error.take() {
            sink.report(error);
        }
    }
}

/// `t.ts(1,7): error TS2322: text`, `t.ts:1:7 - error TS2322: text` or `error TS18003: text`.
fn parse(text: &str) -> Option<Diagnostic> {
    let (place, message) = text.split_once("error TS")?;
    let (code, message) = message.split_once(": ")?;
    if !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let place = place.trim_end().trim_end_matches([':', '-']);
    let location = Location::parse(place);
    if location.is_none() && !place.is_empty() {
        return None;
    }
    let error = Diagnostic::new(Rank::Cause, &format!("TS{code}: {message}"));
    Some(error.at(location))
}
