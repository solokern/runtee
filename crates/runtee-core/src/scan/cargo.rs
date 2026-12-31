//! Cargo, rustc, Clippy, the Rust test harness and nextest.

#![forbid(unsafe_code)]

use super::{
    Claim, Diagnostic, Line, Parser, Rank, Sink, Tests, explain, generic, is_echo, is_excerpt,
    tally::before,
};
use crate::{Location, Runner};

#[derive(Default)]
pub(super) struct Cargo {
    block: Option<Block>,
    /// `---- name stdout ----`: what one failed test printed.
    section: Option<Section>,
    /// Tests since the last `test result:` line. A run that is cut off has no such line.
    pending: Option<Tests>,
    /// From `warning: 'shop' (lib) generated 3 warnings`.
    generated: u64,
    /// Lines that start with `warning:`, for rustc on its own.
    warnings: u64,
}

struct Block {
    error: Diagnostic,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `error[E0308]: ...`, then ` --> file:1:2` and a source excerpt.
    Compiler,
    /// `thread 'x' panicked at file:1:2:`, then the message.
    Panic,
}

struct Section {
    test: String,
    /// The first line of output, in case nothing better explains the failure.
    said: Option<String>,
    explained: bool,
}

impl Parser for Cargo {
    fn runner(&self) -> Runner {
        Runner::Cargo
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        if let Some(block) = &mut self.block {
            if block.takes(line) {
                return Claim::Open;
            }
            self.close_block(sink);
        }
        let claim = self.header(line, sink);
        match &mut self.section {
            Some(section) if claim == Claim::Pass => {
                section.listen(line.text);
                Claim::Listen
            }
            // Come back for the rest of the section after a nested error.
            Some(_) => Claim::Open,
            None => claim,
        }
    }

    fn finish(&mut self, sink: &mut Sink) {
        self.close_block(sink);
        self.close_section(sink);
        self.commit(sink);
        let warnings = [self.generated, self.warnings];
        sink.state_warnings(warnings.into_iter().find(|n| *n > 0).unwrap_or(0));
    }
}

impl Cargo {
    fn header(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(name) = section_title(text) {
            self.close_section(sink);
            self.section = Some(Section {
                test: name.to_owned(),
                said: None,
                explained: false,
            });
            sink.sign();
            return Claim::Open;
        }
        if text == "failures:" || text.starts_with("test result: ") {
            self.close_section(sink);
        }
        if let Some(rest) = text.strip_prefix("test result: ") {
            let totals = rest.split_once(". ").and_then(|(_, t)| Tests::parse(t));
            if let Some(totals) = totals {
                self.pending = None;
                sink.count(totals);
            }
            return Claim::Done;
        }
        if let Some(case) = text
            .strip_prefix("test ")
            .and_then(|t| t.rsplit_once(" ... "))
        {
            return self.case(case, sink);
        }
        if text.starts_with("running ") && text.contains(" test") {
            // The binary before this one never reported a result, so it must have crashed.
            self.commit(sink);
            return Claim::Done;
        }
        if text.starts_with("thread '")
            && let Some(error) = self.panic(text)
        {
            return self.open(error, Kind::Panic);
        }
        if let Some(rest) = text.strip_prefix("process didn't exit successfully: ") {
            // A crashed test binary names no test, only the signal.
            if let Some((_, how)) = rest.rsplit_once(" (signal: ") {
                let how = how.trim_end_matches(')');
                let message = format!("the test process was ended by signal {how}");
                sink.report(Diagnostic::new(Rank::Cause, &message));
            }
            return Claim::Done;
        }
        if line.words.alarming || line.words.warns {
            return self.verdict(line, sink);
        }
        if text.starts_with("Compiling ") || text.starts_with("Finished `") {
            sink.sign();
        }
        Claim::Pass
    }

    /// Lines from rustc, Cargo and nextest that hold one of the telling words.
    fn verdict(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text;
        if let Some(name) = text.strip_prefix("FAIL [").and_then(|r| r.split_once("] ")) {
            sink.report(Diagnostic::test(Rank::Named, nextest_name(name.1)));
            return Claim::Done;
        }
        if text.starts_with("Summary [") {
            if let Some((_, totals)) = text.split_once(" run: ") {
                sink.count(Tests::parse(totals).unwrap_or(Tests::NONE));
            }
            return Claim::Done;
        }
        if line.indent() > 0 && self.section.is_none() {
            return Claim::Pass;
        }
        if let Some(message) = text.strip_prefix("warning: ") {
            return self.warning(message);
        }
        if let Some((code, message)) = text
            .strip_prefix("error[")
            .and_then(|r| r.split_once("]: "))
        {
            sink.sign();
            let error = Diagnostic::new(Rank::Cause, &format!("{code}: {message}"));
            return self.open(self.within_test(error), Kind::Compiler);
        }
        let Some(message) = text.strip_prefix("error: ") else {
            return Claim::Pass;
        };
        if is_echo(message) {
            sink.report(Diagnostic::new(Rank::Echo, message));
            return Claim::Done;
        }
        // Without a place it ranks lower, which `close_block` decides.
        let error = Diagnostic::new(Rank::Cause, message);
        self.open(self.within_test(error), Kind::Compiler)
    }

    fn warning(&mut self, message: &str) -> Claim {
        if message.starts_with('`') && message.contains(" generated ") {
            let repeated = before(message, " duplicate").unwrap_or(0);
            let generated = before(message, " warning").unwrap_or(0);
            self.generated += generated.saturating_sub(repeated);
        } else if !message.ends_with(" emitted") {
            self.warnings += 1;
        }
        Claim::Done
    }

    /// `test cart::adds ... ok`
    fn case(&mut self, (name, status): (&str, &str), sink: &mut Sink) -> Claim {
        let result = match status.split([',', ' ']).next() {
            Some("ok") => Tests::PASSED,
            Some("ignored") => Tests::SKIPPED,
            Some("FAILED") => {
                let name = name.trim_end_matches(" - should panic");
                sink.report(Diagnostic::test(Rank::Named, name));
                Tests::FAILED
            }
            _ => return Claim::Pass,
        };
        self.pending = Some(self.pending.unwrap_or(Tests::NONE).plus(result));
        Claim::Done
    }

    /// `thread 'cart::adds' (123) panicked at src/lib.rs:1:2:`
    fn panic(&self, text: &str) -> Option<Diagnostic> {
        let (thread, at) = text.strip_prefix("thread '")?.split_once(" panicked at ")?;
        let (name, _) = thread.split_once('\'')?;
        let mut error = Diagnostic::new(Rank::Cause, "");
        if name != "main" && name != "<unnamed>" {
            error.test = Some(name.to_owned());
        }
        // Rust before 1.73 put the message first: `panicked at 'text', src/lib.rs:1:2`.
        match at.strip_prefix('\'').and_then(|m| m.rsplit_once("', ")) {
            Some((message, place)) => {
                message.clone_into(&mut error.message);
                error.location = Location::parse(place);
            }
            None => error.location = Location::parse(at),
        }
        Some(self.within_test(error))
    }

    /// Inside a section, the section knows best which test it is.
    fn within_test(&self, mut error: Diagnostic) -> Diagnostic {
        if let Some(section) = &self.section {
            error.test = Some(section.test.clone());
        }
        error
    }

    fn open(&mut self, error: Diagnostic, kind: Kind) -> Claim {
        self.block = Some(Block { error, kind });
        Claim::Open
    }

    fn close_block(&mut self, sink: &mut Sink) {
        let Some(Block { mut error, .. }) = self.block.take() else {
            return;
        };
        if let Some(section) = &mut self.section {
            section.explained = true;
            // A doctest runs from a temporary file, but its name says where it comes from.
            error.location = doctest_place(&section.test).or(error.location);
        }
        if error.location.is_none() && error.test.is_none() {
            error.rank = Rank::Named;
        }
        sink.report(error);
    }

    fn close_section(&mut self, sink: &mut Sink) {
        let Some(section) = self.section.take().filter(|s| !s.explained) else {
            return;
        };
        let said = section.said.unwrap_or_default();
        // `note: test did not panic as expected at src/lib.rs:24:8`
        let (message, place) = match said.rsplit_once(" at ") {
            Some((message, at)) if Location::parse(at).is_some() => (message, Location::parse(at)),
            _ => (said.as_str(), None),
        };
        let message = message
            .trim_start_matches("note: ")
            .trim_start_matches("Error: ");
        sink.report(Diagnostic {
            message: message.to_owned(),
            location: doctest_place(&section.test).or(place),
            ..Diagnostic::test(Rank::Cause, &section.test)
        });
    }

    fn commit(&mut self, sink: &mut Sink) {
        if let Some(pending) = self.pending.take() {
            sink.count(pending);
        }
    }
}

impl Block {
    /// False if the line is no longer part of the error.
    fn takes(&mut self, line: &Line<'_>) -> bool {
        let text = line.text;
        match self.kind {
            Kind::Panic => {
                let over = text.is_empty() && !self.error.message.is_empty();
                if over || text.starts_with("note: ") || text.starts_with("stack backtrace:") {
                    return false;
                }
                if !text.is_empty() {
                    explain(&mut self.error, text);
                }
                true
            }
            Kind::Compiler => {
                if text.is_empty() {
                    return false;
                }
                if let Some(place) = text.strip_prefix("--> ") {
                    self.error.location = self.error.location.take().or(Location::parse(place));
                } else if is_excerpt(text) {
                    let label = text.rsplit_once('^').map_or("", |(_, label)| label.trim());
                    if self.error.detail.is_empty() {
                        self.error.add_detail(label);
                    }
                } else if text.contains("undefined reference to ")
                    || text.ends_with(", referenced from:")
                {
                    self.error.add_detail(text);
                } else if (line.indent() == 0 && !text.starts_with("..."))
                    // Other tools start with `error: ` as well, and indent the real errors.
                    || generic::names_a_place(line)
                {
                    return false;
                }
                true
            }
        }
    }
}

impl Section {
    /// Keeps the line that best explains why the test failed.
    fn listen(&mut self, text: &str) {
        if text.is_empty() || text.ends_with("stderr:") {
            return;
        }
        let telling = text.starts_with("Error: ") || text.starts_with("note: test did not panic");
        if telling || self.said.is_none() {
            self.said = Some(text.to_owned());
        }
    }
}

/// `---- cart::adds stdout ----`
fn section_title(text: &str) -> Option<&str> {
    let title = text.strip_prefix("---- ")?.strip_suffix(" ----")?;
    title
        .strip_suffix(" stdout")
        .or_else(|| title.strip_suffix(" stderr"))
}

/// `src/lib.rs - add (line 3)`
fn doctest_place(name: &str) -> Option<Location> {
    let (file, rest) = name.split_once(" - ")?;
    let (_, line) = rest.rsplit_once("(line ")?;
    let line = line.trim_end_matches(')').parse().ok()?;
    let place = Location::new(file, Some(line), None);
    place.has_extension("rs").then_some(place)
}

/// Newer versions count the tests in front: `(3/9) shop cart::adds`.
fn nextest_name(text: &str) -> &str {
    let text = text.trim();
    let counted = text.strip_prefix('(').and_then(|r| r.split_once(") "));
    counted.map_or(text, |(_, name)| name.trim())
}
