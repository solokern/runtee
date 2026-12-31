//! `go build`, `go vet` and `go test`.

#![forbid(unsafe_code)]

use super::{Claim, Diagnostic, Line, Parser, Rank, Sink, Tests, explain};
use crate::{Location, Runner};
use std::collections::VecDeque;

/// Verbose tests print before anyone knows whether they fail. This many are remembered.
const MAX_TESTS: usize = 64;
const MAX_MESSAGES: usize = 8;

#[derive(Default)]
pub(super) struct Go {
    /// The test that `=== RUN` announced last. Only `-v` prints that.
    running: Option<String>,
    /// What running tests have logged so far.
    logs: VecDeque<(String, Vec<Diagnostic>)>,
    /// The test that `--- FAIL:` or another result announced last.
    ended: Option<Ended>,
    /// The message that indented lines still belong to.
    message: Option<(Owner, Diagnostic)>,
    panic: Option<Diagnostic>,
}

struct Ended {
    name: String,
    failed: bool,
}

/// Who a log message belongs to.
enum Owner {
    /// A test whose result is not known yet.
    Running(String),
    Failed,
    /// A test that passed or was skipped.
    Harmless,
}

impl Parser for Go {
    fn runner(&self) -> Runner {
        Runner::Go
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(panic) = &mut self.panic {
            if !is_verdict(line.raw) {
                if let Some(frame) = Location::parse(text.split(" +0x").next().unwrap_or(text)) {
                    let ours = !frame.is_foreign() && !is_runtime(&frame);
                    if panic.location.is_none() && ours && frame.has_extension("go") {
                        panic.location = Some(frame);
                    }
                }
                return Claim::Open;
            }
            sink.report(
                self.panic
                    .take()
                    .unwrap_or_else(|| Diagnostic::new(Rank::Echo, "")),
            );
        }
        if text.is_empty() {
            return Claim::Open;
        }
        if let Some((_, message)) = &mut self.message {
            if line.indent() > 4 && message_line(text).is_none() && !text.starts_with("--- ") {
                testify(message, text);
                return Claim::Open;
            }
            self.close_message(sink);
        }
        self.header(line, sink)
    }

    fn finish(&mut self, sink: &mut Sink) {
        if let Some(panic) = self.panic.take() {
            sink.report(panic);
        }
        self.close_message(sink);
    }
}

impl Go {
    fn header(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(rest) = text.strip_prefix("=== ") {
            let Some((verb, name)) = rest.split_once(' ') else {
                return Claim::Pass;
            };
            if !matches!(verb, "RUN" | "CONT" | "NAME" | "PAUSE") {
                return Claim::Pass;
            }
            self.running = Some(name.trim().to_owned());
            self.ended = None;
            sink.sign();
            return Claim::Open;
        }
        if let Some((status, name)) = text.strip_prefix("--- ").and_then(|r| r.split_once(": ")) {
            return self.result(status, name, sink);
        }
        if is_verdict(line.raw) {
            sink.sign();
            self.running = None;
            self.ended = None;
            self.logs.clear();
            return Claim::Done;
        }
        if line.raw.starts_with("panic: ") || line.raw.starts_with("fatal error: ") {
            let (_, message) = text.split_once(": ").unwrap_or(("", text));
            let test = self.ended.take().map(|e| e.name).or(self.running.take());
            self.panic = Some(Diagnostic {
                test,
                ..Diagnostic::new(Rank::Cause, message.trim_end_matches(" [recovered]"))
            });
            return Claim::Open;
        }
        self.message(line, sink)
    }

    /// `--- FAIL: TestCart/two_items (0.00s)`
    fn result(&mut self, status: &str, name: &str, sink: &mut Sink) -> Claim {
        let tests = match status {
            "PASS" => Tests::PASSED,
            "FAIL" => Tests::FAILED,
            "SKIP" => Tests::SKIPPED,
            _ => return Claim::Pass,
        };
        let name = name.rsplit_once(" (").map_or(name, |(name, _)| name);
        // Without -v, passing tests are not listed, so their number is unknown.
        let passed = self.running.as_ref().and(tests.passed);
        sink.count(Tests { passed, ..tests });
        let failed = status == "FAIL";
        let logs = self.logs.iter().position(|(test, _)| test == name);
        let logs = logs.and_then(|i| self.logs.remove(i));
        if failed {
            sink.report(Diagnostic::test(Rank::Named, name));
            for error in logs.into_iter().flat_map(|(_, logs)| logs) {
                sink.report(error);
            }
        }
        self.ended = Some(Ended {
            name: name.to_owned(),
            failed,
        });
        Claim::Open
    }

    /// `    cart_test.go:14: got 2 want 3`, or a compiler error at the margin.
    fn message(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text.strip_prefix("vet: ").unwrap_or(line.text);
        let Some((place, message)) = message_line(text) else {
            // Anything a running test prints is its own business.
            let printing = self.running.is_some() || self.ended.is_some();
            return if printing { Claim::Listen } else { Claim::Pass };
        };
        let error = Diagnostic::new(Rank::Cause, message).at(Some(place));
        if line.indent() == 0 && line.raw.contains(".go:") {
            if error.message.is_empty() {
                return Claim::Pass;
            }
            sink.sign();
            sink.report(error);
            return Claim::Done;
        }
        let (owner, test) = match (&self.ended, &self.running) {
            (Some(ended), _) if ended.failed => (Owner::Failed, ended.name.clone()),
            (Some(ended), _) => (Owner::Harmless, ended.name.clone()),
            (None, Some(name)) => (Owner::Running(name.clone()), name.clone()),
            (None, None) => return Claim::Pass,
        };
        let test = Some(test);
        self.message = Some((owner, Diagnostic { test, ..error }));
        Claim::Open
    }

    fn close_message(&mut self, sink: &mut Sink) {
        match self.message.take() {
            Some((Owner::Failed, error)) => sink.report(error),
            Some((Owner::Running(name), error)) => self.remember(name, error),
            Some((Owner::Harmless, _)) | None => {}
        }
    }

    fn remember(&mut self, name: String, error: Diagnostic) {
        if let Some((_, logs)) = self.logs.iter_mut().find(|(test, _)| *test == name) {
            if logs.len() < MAX_MESSAGES {
                logs.push(error);
            }
            return;
        }
        if self.logs.len() == MAX_TESTS {
            self.logs.pop_front();
        }
        self.logs.push_back((name, vec![error]));
    }
}

/// The lines that end a package: `FAIL`, `FAIL\tshop\t0.1s`, `ok  \tshop\t0.1s`, `PASS`.
fn is_verdict(raw: &str) -> bool {
    matches!(raw, "FAIL" | "PASS")
        || ["FAIL\t", "ok  \t", "?   \t", "exit status "]
            .iter()
            .any(|start| raw.starts_with(start))
}

/// `cart_test.go:14: got 2 want 3`. The message is empty if it only starts on the next line.
fn message_line(text: &str) -> Option<(Location, &str)> {
    if !text.contains(':') {
        return None;
    }
    let (place, message) = match text.split_once(": ") {
        Some(parts) => parts,
        None => (text.strip_suffix(':')?, ""),
    };
    let location = Location::parse(place)?;
    location
        .has_extension("go")
        .then_some((location, message.trim()))
}

/// Testify explains itself in a table: `Error:`, `expected:`, `actual  :`.
fn testify(error: &mut Diagnostic, text: &str) {
    let (key, value) = text.split_once(':').unwrap_or(("", text));
    match key.trim_end() {
        "Error Trace" | "Test" | "Diff" => {}
        "Error" => explain(error, value.trim()),
        "Messages" => error.add_detail(value.trim()),
        _ => explain(error, text),
    }
}

/// Every panic passes through the runtime and the testing package first.
fn is_runtime(frame: &Location) -> bool {
    ["/src/runtime/", "/src/testing/"]
        .iter()
        .any(|part| frame.file.contains(part))
}
