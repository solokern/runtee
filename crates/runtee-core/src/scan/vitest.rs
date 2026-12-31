//! Vitest.

#![forbid(unsafe_code)]

use super::{Claim, Diagnostic, Line, Parser, Rank, Sink, Tests, stack};
use crate::{Location, Runner};

/// One failure has never been longer than this. Beyond it, something else is going on.
const MAX_LINES: u32 = 2000;

#[derive(Default)]
pub(super) struct Vitest {
    block: Option<Block>,
}

enum Block {
    Failure {
        /// The same error in several tests is printed once, below all of their names.
        tests: Vec<(Option<String>, Option<Location>)>,
        error: Diagnostic,
        lines: u32,
    },
    /// `stdout | cart.test.js > adds`, up to the next blank line.
    Output,
}

impl Parser for Vitest {
    fn runner(&self) -> Runner {
        Runner::Vitest
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(claim) = self.continue_block(line) {
            return claim;
        }
        // `⎯⎯⎯ Unhandled Rejection ⎯⎯⎯`, but not the plural title above it.
        let ruled = text.starts_with('⎯');
        if ruled && text.contains("Unhandled ") && !text.contains("Errors") {
            self.close(sink);
            return self.open(vec![(None, None)]);
        }
        if ruled {
            self.close(sink);
            return Claim::Done;
        }
        if let Some(name) = text.strip_prefix("FAIL  ") {
            let test = test_name(name);
            if let Some(Block::Failure { tests, error, .. }) = &mut self.block
                && error.message.is_empty()
            {
                tests.push(test);
                return Claim::Open;
            }
            self.close(sink);
            return self.open(vec![test]);
        }
        if let Some(totals) = text.strip_prefix("Tests  ").filter(|t| t.ends_with(')')) {
            sink.count(Tests::parse(totals).unwrap_or(Tests::NONE));
            return Claim::Done;
        }
        if text.starts_with("Test Files  ") {
            sink.sign();
            return Claim::Done;
        }
        if text.starts_with("stdout | ") || text.starts_with("stderr | ") {
            self.block = Some(Block::Output);
            return Claim::Open;
        }
        Claim::Pass
    }

    fn finish(&mut self, sink: &mut Sink) {
        self.close(sink);
    }
}

impl Vitest {
    /// `None` if the line has to be looked at as a possible title.
    fn continue_block(&mut self, line: &Line<'_>) -> Option<Claim> {
        let text = line.text;
        match self.block.as_mut()? {
            Block::Output if text.is_empty() => {
                self.block = None;
                Some(Claim::Done)
            }
            Block::Output => Some(Claim::Listen),
            Block::Failure { error, lines, .. } => {
                *lines += 1;
                if text.starts_with('⎯') || text.starts_with("FAIL  ") || *lines > MAX_LINES {
                    return None;
                }
                body(error, text);
                Some(Claim::Open)
            }
        }
    }

    fn open(&mut self, tests: Vec<(Option<String>, Option<Location>)>) -> Claim {
        self.block = Some(Block::Failure {
            tests,
            error: Diagnostic::new(Rank::Cause, ""),
            lines: 0,
        });
        Claim::Open
    }

    fn close(&mut self, sink: &mut Sink) {
        let Some(Block::Failure { tests, error, .. }) = self.block.take() else {
            return;
        };
        for (test, file) in tests {
            let location = error.location.clone().or(file);
            sink.report(Diagnostic {
                location,
                test,
                ..error.clone()
            });
        }
    }
}

fn body(error: &mut Diagnostic, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(frame) = stack::frame(text) {
        stack::point(error, frame);
    } else if error.message.is_empty() {
        // `AssertionError: expected 10 to be 9 // Object.is equality`
        let message = text.split(" // ").next().unwrap_or(text);
        message.clone_into(&mut error.message);
    } else if stack::is_difference(text) {
        error.add_detail(text);
    }
}

/// `|web| cart.test.js > cart > adds`, or `cart.test.js [ cart.test.js ]` for a whole file.
fn test_name(text: &str) -> (Option<String>, Option<Location>) {
    let project = text.strip_prefix('|').and_then(|r| r.split_once("| "));
    let text = project.map_or(text, |(_, rest)| rest).trim();
    if let Some((file, test)) = text.split_once(" > ") {
        return (Some(test.to_owned()), Some(Location::new(file, None, None)));
    }
    let file = text.split(" [ ").next().unwrap_or(text);
    (None, Some(Location::new(file, None, None)))
}
