//! One pass over a log, line by line, with bounded memory.
//!
//! Every runner has its own [`Parser`]. A line goes to the parser that is in the middle of
//! something first, and then to the others in the order of [`Runner::ALL`], until one claims it.

#![forbid(unsafe_code)]

mod cargo;
mod eslint;
mod generic;
mod go;
mod jest;
mod pytest;
mod python;
mod sink;
mod stack;
mod swift;
mod tally;
#[cfg(test)]
mod tests;
mod tsc;
mod vitest;

pub use sink::{Diagnostic, Rank};
pub use tally::Tests;

use crate::{Patterns, Preset, Runner, text};
use sink::Sink;
use std::{
    collections::VecDeque,
    io::{self, BufReader, Read},
};

/// Large enough to keep system calls rare, small enough not to matter for memory.
const READ_BUFFER: usize = 64 * 1024;
/// How many of the last lines are kept, and how much of each.
const TAIL_LINES: usize = 10;
const TAIL_WIDTH: usize = 400;

/// How to read a log.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Which formats to look for.
    pub preset: Preset,
    /// The runner guessed from the command line. Only names a log that names no tool itself.
    pub hint: Option<Runner>,
    /// Extra patterns from configuration files.
    pub patterns: Patterns,
}

/// What a log says.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    /// The tool that wrote the log, as far as anyone can tell.
    pub runner: Runner,
    /// Test totals. `None` if the log reports no test results, which is not the same as zero.
    pub tests: Option<Tests>,
    /// Distinct warnings, or the number that the tool itself reports.
    pub warnings: u64,
    /// Distinct errors, the most telling first.
    pub errors: Vec<Diagnostic>,
    /// More distinct errors that were counted but not kept.
    pub errors_dropped: u64,
    /// There were too many errors to count them all, so the real number is higher.
    pub errors_uncounted: bool,
    /// The last line that matched a pass pattern.
    pub pass_line: Option<String>,
    /// The last lines that are not blank.
    pub tail: Vec<String>,
    /// All lines, blank ones included.
    pub lines: u64,
}

/// Reads a log to its end and picks out what matters.
///
/// Memory use does not depend on the size of the log.
///
/// # Errors
///
/// Only if reading fails. A log that makes no sense still has a summary.
pub fn summarize(log: impl Read, options: &Options) -> io::Result<Summary> {
    let mut scanner = Scanner::new(options);
    let reader = BufReader::with_capacity(READ_BUFFER, log);
    let lines = text::for_each_line(reader, |bytes| scanner.line(bytes))?;
    Ok(scanner.finish(lines))
}

/// A line without escape sequences.
struct Line<'a> {
    /// As written, with its indentation.
    raw: &'a str,
    /// Without white space on either side.
    text: &'a str,
    /// Holds a word that tends to announce trouble. Saves most lines from closer looks.
    alarming: bool,
    /// Holds the word "warning".
    warns: bool,
}

impl<'a> Line<'a> {
    fn new(raw: &'a str) -> Self {
        let raw = without_timestamp(raw);
        let (alarming, warns) = trouble(raw);
        Self {
            raw,
            text: raw.trim(),
            alarming,
            warns,
        }
    }

    fn indent(&self) -> usize {
        self.raw.len() - self.raw.trim_start().len()
    }
}

/// What a parser makes of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    /// Not mine. Ask the next one.
    Pass,
    /// Mine, and that was all.
    Done,
    /// Mine, and the next line probably is too.
    Open,
}

trait Parser {
    fn runner(&self) -> Runner;
    /// Blank lines only reach a parser that is open.
    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim;
    /// The log is over. Report whatever is still open.
    fn finish(&mut self, _sink: &mut Sink) {}
}

struct Scanner<'a> {
    options: &'a Options,
    parsers: Vec<Box<dyn Parser>>,
    /// The parser that is in the middle of something.
    open: Option<usize>,
    sink: Sink,
    pass_line: Option<String>,
    tail: VecDeque<String>,
}

impl<'a> Scanner<'a> {
    fn new(options: &'a Options) -> Self {
        let all: [Box<dyn Parser>; 9] = [
            Box::<cargo::Cargo>::default(),
            Box::<go::Go>::default(),
            Box::<pytest::Pytest>::default(),
            Box::<jest::Jest>::default(),
            Box::<vitest::Vitest>::default(),
            Box::<swift::Swift>::default(),
            Box::<tsc::Tsc>::default(),
            Box::<eslint::Eslint>::default(),
            Box::<generic::Generic>::default(),
        ];
        let wanted = |runner| match options.preset {
            Preset::Auto => true,
            Preset::Only(only) => runner == only || runner == Runner::Generic,
        };
        Self {
            options,
            parsers: all.into_iter().filter(|p| wanted(p.runner())).collect(),
            open: None,
            sink: Sink::default(),
            pass_line: None,
            tail: VecDeque::with_capacity(TAIL_LINES),
        }
    }

    fn line(&mut self, bytes: &[u8]) {
        let plain = text::plain(bytes);
        let line = Line::new(&plain);
        if line.text.is_empty() {
            self.ask_open(&line);
            return;
        }
        self.remember(line.raw);
        if !self.options.patterns.is_empty() && self.custom(line.text) {
            return;
        }
        let asked = self.open;
        if self.ask_open(&line) != Claim::Pass {
            return;
        }
        for (i, parser) in self.parsers.iter_mut().enumerate() {
            if asked == Some(i) {
                continue;
            }
            self.sink.runner = parser.runner();
            match parser.line(&line, &mut self.sink) {
                Claim::Pass => {}
                Claim::Done => return,
                Claim::Open => {
                    self.open = Some(i);
                    return;
                }
            }
        }
    }

    fn ask_open(&mut self, line: &Line<'_>) -> Claim {
        let Some(open) = self.open.take() else {
            return Claim::Pass;
        };
        let Some(parser) = self.parsers.get_mut(open) else {
            return Claim::Pass;
        };
        self.sink.runner = parser.runner();
        let claim = parser.line(line, &mut self.sink);
        if claim == Claim::Open {
            self.open = Some(open);
        }
        claim
    }

    /// Applies the configured patterns. They come before every built-in rule.
    fn custom(&mut self, line: &str) -> bool {
        if self.options.patterns.is_pass(line) {
            self.pass_line = Some(text::clip(line, TAIL_WIDTH));
            return true;
        }
        let Some(found) = self.options.patterns.error(line) else {
            return false;
        };
        self.sink.runner = Runner::Generic;
        self.sink.report(found);
        true
    }

    fn remember(&mut self, raw: &str) {
        // Reusing the oldest string keeps this free of allocations for most lines.
        let mut line = if self.tail.len() == TAIL_LINES {
            self.tail.pop_front().unwrap_or_default()
        } else {
            String::new()
        };
        line.clear();
        line.extend(raw.trim_end().chars().take(TAIL_WIDTH));
        self.tail.push_back(line);
    }

    fn finish(mut self, lines: u64) -> Summary {
        for parser in &mut self.parsers {
            self.sink.runner = parser.runner();
            parser.finish(&mut self.sink);
        }
        let runner = match self.options.preset {
            Preset::Only(runner) => runner,
            Preset::Auto => self.sink.likely_runner(self.options.hint),
        };
        let (tests, warnings) = (self.sink.tests(), self.sink.warnings());
        let found = self.sink.into_errors();
        Summary {
            runner,
            tests,
            warnings,
            errors: found.errors,
            errors_dropped: found.dropped,
            errors_uncounted: found.or_more,
            pass_line: self.pass_line,
            tail: self.tail.into(),
            lines,
        }
    }
}

/// Looks for telling words in one pass: `(alarming, warns)`.
fn trouble(text: &str) -> (bool, bool) {
    let bytes = text.as_bytes();
    let (mut alarming, mut warns) = (false, false);
    for (i, byte) in bytes.iter().enumerate() {
        let words: &[&str] = match byte.to_ascii_lowercase() {
            b'e' => &["error", "exception", "err!"],
            b'f' => &["fail", "fatal"],
            b'p' => &["panic", "permission denied"],
            b'n' => &["not found", "no such"],
            b's' => &["segmentation"],
            b'u' => &["undefined"],
            b'c' => &["cannot"],
            b't' => &["traceback"],
            b'l' => &["elifecycle"],
            b'w' => &["warn"],
            _ => continue,
        };
        let rest = bytes.get(i..).unwrap_or_default();
        let found = words.iter().any(|word| {
            let start = rest.get(..word.len());
            start.is_some_and(|s| s.eq_ignore_ascii_case(word.as_bytes()))
        });
        if found && matches!(byte, b'w' | b'W') {
            warns = true;
        } else {
            alarming |= found;
        }
    }
    (alarming, warns)
}

/// CI systems put `2026-12-31T08:44:52.0620000Z ` in front of every line.
fn without_timestamp(line: &str) -> &str {
    let Some((stamp, rest)) = line.split_once(' ').filter(|(s, _)| s.ends_with('Z')) else {
        return line;
    };
    let mut parts = stamp.trim_end_matches('Z').split(['-', 'T', ':', '.']);
    let digits = |n: usize| move |p: &str| p.len() == n && p.bytes().all(|b| b.is_ascii_digit());
    let date =
        parts.next().is_some_and(digits(4)) && (0..5).all(|_| parts.next().is_some_and(digits(2)));
    if date { rest } else { line }
}

/// `2026-12-31 02:46:30.679 app[1:2] error: x` is what a program logged, not a verdict.
fn is_program_log(text: &str) -> bool {
    let mut parts = text.splitn(3, ' ');
    let date = parts.next().is_some_and(|d| {
        let mut parts = d.split('-');
        d.len() == 10 && parts.all(|p| p.bytes().all(|b| b.is_ascii_digit()))
    });
    date && parts.next().is_some_and(|time| time.contains(':'))
}

/// Source excerpts repeat code and messages: `12 | let x`, `| ^^^ help`, `> 3 | test(`.
fn is_excerpt(text: &str) -> bool {
    let text = text.strip_prefix("> ").unwrap_or(text).trim_start();
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.trim_start().starts_with(['|', '│']) || text.starts_with("`- ")
}

/// The rest of a line after its leading symbols, such as ✔ or ✘. Unicode calls ℹ a letter.
fn unmark(text: &str) -> &str {
    let symbol = |c: char| c == ' ' || c == 'ℹ' || (!c.is_ascii() && !c.is_alphanumeric());
    text.trim_start_matches(symbol)
}

/// Says only that something before it failed.
fn is_echo(message: &str) -> bool {
    const STARTS: [&str; 16] = [
        "aborting due to",
        "Build failed",
        "build failed",
        "Command failed with exit code",
        "could not compile",
        "doctest failed, to rerun",
        "emit-module command failed",
        "fatalError",
        "linker command failed",
        "Process completed with exit code",
        "process didn't exit successfully",
        "Recipe `",
        "script \"",
        "SwiftCompile ",
        "test failed, to rerun",
        "test run failed",
    ];
    let message = message.trim_start_matches("error: ");
    STARTS.iter().any(|start| message.starts_with(start))
        || message.contains("failed with a nonzero exit code")
        || message.contains(" target failed")
        || message.contains(" targets failed")
        || message.contains(" target(s) failed")
}

/// Takes `text` as the message, or as a detail once there is a message.
fn explain(diagnostic: &mut Diagnostic, text: &str) {
    if diagnostic.message.is_empty() {
        text.clone_into(&mut diagnostic.message);
    } else {
        diagnostic.add_detail(text);
    }
}
