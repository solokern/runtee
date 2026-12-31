//! One pass over a log, line by line, with bounded memory.
//!
//! Every runner has its own [`Parser`]. A line goes to the parser that is in the middle of
//! something first, and then to the others in the order of [`Runner::ALL`], until one claims it.

#![forbid(unsafe_code)]

mod apple;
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

use crate::{Patterns, Preset, Runner, patterns::Matcher, text};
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
    /// Extra patterns from configuration files. They add quotes, and cannot change a verdict.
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
    /// The strongest sign of a failure, whether it is among `errors` or not. Only the built-in
    /// rules have a say in this, so that no configured pattern can hide or invent a failure.
    pub evidence: Option<Rank>,
    /// Lines that look like an error, but were left out because they match a pass pattern.
    pub excused: u64,
    /// Matching the configured patterns took too long, so they were not tried on every line.
    pub patterns_gave_up: bool,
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
    words: Words,
    /// Matches a pass pattern, so it takes more than a suspicious word to report it.
    excused: bool,
}

impl<'a> Line<'a> {
    fn new(raw: &'a str) -> Self {
        let raw = without_timestamp(raw);
        Self {
            raw,
            text: raw.trim(),
            words: Words::of(raw),
            excused: false,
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
    /// The next line may be mine. This one is just something that a test printed.
    Listen,
    /// What I had open ended before this line, so ask everyone about it, me included.
    Over,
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
    patterns: Matcher<'a>,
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
            patterns: Matcher::new(&options.patterns),
            sink: Sink::default(),
            pass_line: None,
            tail: VecDeque::with_capacity(TAIL_LINES),
        }
    }

    fn line(&mut self, bytes: &[u8]) {
        let plain = text::plain(bytes);
        let mut line = Line::new(&plain);
        if line.text.is_empty() {
            self.ask_open(&line);
            return;
        }
        self.remember(line.raw);
        // Every line goes to the parsers, whatever the patterns say about it. These may come from a
        // repository that has something to hide.
        let found = self.patterns.look(line.text);
        line.excused = found.pass;
        let claim = self.ask(&line);
        if found.pass {
            self.pass_line = Some(text::clip(line.text, TAIL_WIDTH));
        }
        let is_known = !matches!(claim, Claim::Pass | Claim::Listen);
        if let Some(error) = found.error.filter(|_| !is_known) {
            self.sink.runner = Runner::Generic;
            self.sink.report(error);
        }
    }

    fn ask(&mut self, line: &Line<'_>) -> Claim {
        let mut asked = self.open;
        match self.ask_open(line) {
            Claim::Pass => {}
            Claim::Over => asked = None,
            claim => return claim,
        }
        for (i, parser) in self.parsers.iter_mut().enumerate() {
            if asked == Some(i) {
                continue;
            }
            self.sink.runner = parser.runner();
            let claim = parser.line(line, &mut self.sink);
            match claim {
                Claim::Pass | Claim::Over => {}
                Claim::Done => return claim,
                Claim::Open | Claim::Listen => {
                    self.open = Some(i);
                    return claim;
                }
            }
        }
        Claim::Pass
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
        if matches!(claim, Claim::Open | Claim::Listen) {
            self.open = Some(open);
        }
        claim
    }

    fn remember(&mut self, raw: &str) {
        // Reusing the oldest string keeps this free of allocations for most lines.
        let mut line = if self.tail.len() == TAIL_LINES {
            self.tail.pop_front().unwrap_or_default()
        } else {
            String::new()
        };
        line.clear();
        line.push_str(text::start(raw.trim_end(), TAIL_WIDTH));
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
        let (evidence, excused) = (self.sink.evidence, self.sink.excused);
        let found = self.sink.into_errors();
        Summary {
            runner,
            tests,
            warnings,
            errors: found.errors,
            errors_dropped: found.dropped,
            errors_uncounted: found.or_more,
            evidence,
            excused,
            patterns_gave_up: self.patterns.gave_up(),
            pass_line: self.pass_line,
            tail: self.tail.into(),
            lines,
        }
    }
}

/// Telling words, in any letter case. They save most lines from closer looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Words {
    /// Holds a word that tends to announce trouble.
    alarming: bool,
    /// That word is not just "error" or "fail", which many tools print when all is well.
    rare: bool,
    /// Holds the word "warning".
    warns: bool,
}

impl Words {
    fn of(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut found = Self::default();
        for (i, pair) in bytes.windows(2).enumerate() {
            let &[first, second] = pair else { break };
            // Two letters rule out nearly every position of most lines. 0x20 makes them small.
            let words: &[&str] = match (first | 0x20, second | 0x20) {
                (b'e', b'r') => &["error", "err!"],
                (b'e', b'x') => &["exception"],
                (b'e', b'l') => &["elifecycle"],
                (b'f', b'a') => &["fail", "fatal"],
                (b'p', b'a') => &["panic"],
                (b'p', b'e') => &["permission denied"],
                (b'n', b'o') => &["not found", "no such"],
                (b's', b'e') => &["segmentation"],
                (b'u', b'n') => &["undefined"],
                (b'c', b'a') => &["cannot"],
                (b't', b'r') => &["traceback"],
                (b'w', b'a') => &["warn"],
                _ => continue,
            };
            let rest = bytes.get(i..).unwrap_or_default();
            let starts = |word: &&str| {
                let start = rest.get(..word.len());
                start.is_some_and(|s| s.eq_ignore_ascii_case(word.as_bytes()))
            };
            match words.iter().copied().find(starts) {
                None => {}
                Some("warn") => found.warns = true,
                Some(word) => {
                    found.alarming = true;
                    found.rare |= !matches!(word, "error" | "fail");
                }
            }
        }
        found
    }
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
    let phrases = [
        "failed with a nonzero exit code",
        " target failed",
        " targets failed",
        " target(s) failed",
    ];
    STARTS.iter().any(|start| message.starts_with(start))
        || (message.contains("failed") && phrases.iter().any(|p| message.contains(p)))
}

/// Takes `text` as the message, or as a detail once there is a message.
fn explain(diagnostic: &mut Diagnostic, text: &str) {
    if diagnostic.message.is_empty() {
        text.clone_into(&mut diagnostic.message);
    } else {
        diagnostic.add_detail(text);
    }
}
