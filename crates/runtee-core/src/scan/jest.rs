//! Jest.

#![forbid(unsafe_code)]

use super::{Claim, Diagnostic, Line, Parser, Rank, Sink, Tests, stack, unmark};
use crate::{Location, Runner};

/// Everything below a `●` title is indented by at least this much.
const BODY_INDENT: usize = 4;

#[derive(Default)]
pub(super) struct Jest {
    /// The test file from the last `FAIL` line.
    suite: Option<Location>,
    block: Option<Block>,
    /// Long runs print every failure a second time at the end.
    repeating: bool,
}

enum Block {
    Failure(Diagnostic),
    /// Console output, or a failure that is already known.
    Noise,
}

impl Parser for Jest {
    fn runner(&self) -> Runner {
        Runner::Jest
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(block) = &mut self.block {
            if text.is_empty() || line.indent() >= BODY_INDENT {
                let Block::Failure(error) = block else {
                    return Claim::Listen;
                };
                body(error, text);
                return Claim::Open;
            }
            self.close(sink);
        }
        if text.starts_with('●') && line.indent() > 0 {
            self.block = Some(self.title(unmark(text)));
            return Claim::Open;
        }
        if let Some(rest) = line.raw.strip_prefix("FAIL ") {
            self.suite = rest.split_whitespace().find_map(test_file);
            return if self.suite.is_some() {
                Claim::Done
            } else {
                Claim::Pass
            };
        }
        if let Some(totals) = text
            .strip_prefix("Tests: ")
            .filter(|t| t.ends_with(" total"))
        {
            sink.count(Tests::parse(totals).unwrap_or(Tests::NONE));
            return Claim::Done;
        }
        if text.starts_with("Test Suites: ") {
            sink.sign();
            return Claim::Done;
        }
        if text == "Summary of all failing tests" {
            self.repeating = true;
            return Claim::Done;
        }
        Claim::Pass
    }

    fn finish(&mut self, sink: &mut Sink) {
        self.close(sink);
    }
}

impl Jest {
    fn title(&self, title: &str) -> Block {
        if self.repeating || title.starts_with("Console") {
            return Block::Noise;
        }
        let error = if title == "Test suite failed to run" {
            Diagnostic::new(Rank::Cause, "")
        } else {
            Diagnostic::test(Rank::Cause, title)
        };
        Block::Failure(error.at(self.suite.clone()))
    }

    fn close(&mut self, sink: &mut Sink) {
        if let Some(Block::Failure(error)) = self.block.take() {
            sink.report(error);
        }
    }
}

fn body(error: &mut Diagnostic, text: &str) {
    if text.is_empty() {
        return;
    }
    if error.message.is_empty() {
        // `expect(received).toBe(expected) // Object.is equality`
        let message = text.split(" // ").next().unwrap_or(text);
        message.clone_into(&mut error.message);
    } else if stack::is_difference(text) {
        error.add_detail(text);
    } else if let Some(frame) = stack::frame(text) {
        stack::point(error, frame);
    }
}

/// `./cart.test.js`, but not the project name or the time around it.
fn test_file(word: &str) -> Option<Location> {
    let (_, extension) = word.rsplit_once('.')?;
    let is_extension = !extension.is_empty() && extension.bytes().all(|b| b.is_ascii_alphabetic());
    is_extension.then(|| Location::new(word, None, None))
}
