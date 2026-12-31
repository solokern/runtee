//! Extra error and success patterns from configuration files.

#![forbid(unsafe_code)]

use crate::{
    location::Location,
    scan::{Diagnostic, Rank},
    text::clip,
};
use regex_lite::{Regex, RegexBuilder};
use std::{
    fmt,
    time::{Duration, Instant},
};

// Patterns can come from a repository that nobody has reviewed. The engine takes time in
// proportion to the size of the pattern times the length of the text, so both have a limit here.
// `Matcher` limits the time that all of them take together.
const MAX_PATTERNS: usize = 32;
const MAX_LENGTH: usize = 512;
const MAX_COMPILED: usize = 16 * 1024;
const MAX_TEXT: usize = 512;
/// For all patterns on all lines of one log. The time limit of the command is over by then, so
/// nothing else would stop them.
const BUDGET: Duration = Duration::from_millis(250);

/// Compiled patterns. The default has none and costs nothing.
///
/// They decide which lines are quoted, and never whether a run counts as passed.
#[derive(Clone, Debug, Default)]
pub struct Patterns {
    layers: Vec<Layer>,
}

/// The patterns of one configuration file.
#[derive(Clone, Debug)]
struct Layer {
    error: Vec<Regex>,
    pass: Vec<Regex>,
}

/// A pattern that cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    /// The pattern as written.
    pub pattern: String,
    /// What is wrong with it.
    pub reason: String,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pattern {:?}: {}", clip(&self.pattern, 80), self.reason)
    }
}

impl std::error::Error for PatternError {}

impl Patterns {
    /// Compiles both lists.
    ///
    /// An error pattern may name the groups `file`, `line`, `column` and `message`. Without
    /// `message`, the whole line is quoted. A line that matches a pass pattern is not quoted just
    /// because it looks like an error, and a passing run quotes the last one. What a parser knows
    /// for certain, such as a compiler error or a test total, is not up to patterns.
    ///
    /// ```
    /// use runtee_core::Patterns;
    ///
    /// let error = [r"^LINT (?<file>\S+):(?<line>\d+) (?<message>.+)$"];
    /// assert!(Patterns::new(&error, &[r"^0 findings$"]).is_ok());
    /// assert!(Patterns::new(&["("], &[]).is_err());
    /// ```
    ///
    /// # Errors
    ///
    /// The first pattern that is not a valid regular expression, or that is over a size limit.
    pub fn new<S: AsRef<str>>(error: &[S], pass: &[S]) -> Result<Self, PatternError> {
        let (error, pass) = (compile_all(error)?, compile_all(pass)?);
        let is_empty = error.is_empty() && pass.is_empty();
        let layers = (!is_empty).then_some(Layer { error, pass });
        Ok(Self {
            layers: layers.into_iter().collect(),
        })
    }

    /// Adds the patterns of another file.
    ///
    /// Files do not get in each other's way: a pass pattern only excuses lines from the error
    /// patterns next to it, and every file has its own share of the time for matching.
    pub fn add(&mut self, other: Self) {
        self.layers.extend(other.layers);
    }
}

/// What the patterns say about a line.
#[derive(Default)]
pub(crate) struct Match {
    pub(crate) pass: bool,
    pub(crate) error: Option<Diagnostic>,
}

/// Patterns at work on one log.
pub(crate) struct Matcher<'a> {
    layers: Vec<(&'a Layer, Timer)>,
}

impl<'a> Matcher<'a> {
    pub(crate) fn new(patterns: &'a Patterns) -> Self {
        let files = u32::try_from(patterns.layers.len()).unwrap_or(u32::MAX);
        let share = Timer(BUDGET / files.max(1));
        Self {
            layers: patterns.layers.iter().map(|l| (l, share)).collect(),
        }
    }

    pub(crate) fn look(&mut self, line: &str) -> Match {
        let mut found = Match::default();
        if self.layers.is_empty() {
            return found;
        }
        let line = bounded(line);
        for (layer, timer) in &mut self.layers {
            if timer.first(&layer.pass, line).is_some() {
                found.pass = true;
            } else if found.error.is_none() {
                let pattern = timer.first(&layer.error, line);
                found.error = pattern.and_then(|p| timer.time(|| diagnostic(p, line)));
            }
        }
        found
    }

    /// True once some patterns are no longer tried because they took too long.
    pub(crate) fn gave_up(&self) -> bool {
        self.layers.iter().any(|(_, timer)| timer.0.is_zero())
    }
}

/// The time that is left.
#[derive(Clone, Copy)]
struct Timer(Duration);

impl Timer {
    fn time<T>(&mut self, work: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let done = work();
        self.0 = self.0.saturating_sub(start.elapsed());
        done
    }

    /// The first pattern that matches. One pattern on one line is quick, whatever it is, so
    /// looking at the clock in between is enough.
    fn first<'p>(&mut self, patterns: &'p [Regex], line: &str) -> Option<&'p Regex> {
        patterns
            .iter()
            .find(|p| !self.0.is_zero() && self.time(|| p.is_match(line)))
    }
}

fn diagnostic(pattern: &Regex, line: &str) -> Option<Diagnostic> {
    let found = pattern.captures(line)?;
    let group = |name| found.name(name).map(|m| m.as_str());
    let number = |name| group(name).and_then(|n| n.parse().ok());
    let mut diagnostic = Diagnostic::new(Rank::Custom, group("message").unwrap_or(line));
    diagnostic.location =
        group("file").map(|file| Location::new(file, number("line"), number("column")));
    Some(diagnostic)
}

fn compile_all<S: AsRef<str>>(patterns: &[S]) -> Result<Vec<Regex>, PatternError> {
    if let Some(extra) = patterns.get(MAX_PATTERNS) {
        return Err(problem(
            extra.as_ref(),
            "comes after the limit of 32 patterns",
        ));
    }
    patterns.iter().map(|p| compile(p.as_ref())).collect()
}

fn compile(pattern: &str) -> Result<Regex, PatternError> {
    if pattern.len() > MAX_LENGTH {
        return Err(problem(pattern, "is longer than 512 bytes"));
    }
    let mut builder = RegexBuilder::new(pattern);
    let regex = builder.size_limit(MAX_COMPILED).build();
    let regex = regex.map_err(|e| problem(pattern, e.to_string()))?;
    if regex.is_match("") {
        return Err(problem(
            pattern,
            "matches an empty line, so it matches everything",
        ));
    }
    Ok(regex)
}

fn problem(pattern: &str, reason: impl Into<String>) -> PatternError {
    PatternError {
        pattern: pattern.to_owned(),
        reason: reason.into(),
    }
}

/// The start of the line, cut between two characters.
fn bounded(line: &str) -> &str {
    if line.len() <= MAX_TEXT {
        return line;
    }
    let mut cuts = (0..=MAX_TEXT).rev();
    cuts.find_map(|end| line.get(..end)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_become_a_diagnostic() {
        let pattern = r"^LINT (?<file>\S+):(?<line>\d+):(?<column>\d+) (?<message>.+)$";
        let patterns = Patterns::new(&[pattern, "^BAD "], &[]).unwrap();
        let mut matcher = Matcher::new(&patterns);
        let found = matcher.look("LINT a.sql:3:9 no index").error.unwrap();
        assert_eq!(found.location.unwrap().to_string(), "a.sql:3:9");
        assert_eq!(found.message, "no index");
        let whole = matcher.look("BAD news").error.unwrap();
        assert_eq!((whole.location, whole.message.as_str()), (None, "BAD news"));
        assert!(matcher.look("fine").error.is_none());
    }

    #[test]
    fn a_file_only_excuses_lines_from_its_own_patterns() {
        let mut patterns = Patterns::new(&["^LINT "], &["^LINT 0 "]).unwrap();
        patterns.add(Patterns::new(&["^R "], &[".+"]).unwrap());
        let mut matcher = Matcher::new(&patterns);
        let mut look = |line| {
            let found = matcher.look(line);
            (found.pass, found.error.is_some())
        };
        assert_eq!(look("LINT 3 findings"), (true, true));
        assert_eq!(look("LINT 0 findings"), (true, false));
        assert_eq!(look("R x"), (true, false));
    }

    #[test]
    fn a_file_that_wastes_time_only_wastes_its_own() {
        let mut patterns = Patterns::new(&["^LINT "], &[]).unwrap();
        patterns.add(Patterns::new(&["a?".repeat(45) + &"a".repeat(45)], &[]).unwrap());
        let mut matcher = Matcher::new(&patterns);
        let line = "a".repeat(44) + "b";
        let start = Instant::now();
        while !matcher.gave_up() {
            assert!(matcher.look(&line.repeat(11)).error.is_none());
        }
        assert!(start.elapsed() < 4 * BUDGET);
        assert!(matcher.look("LINT x").error.is_some());
    }

    #[test]
    fn limits() {
        let reason = |patterns: &[&str]| Patterns::new(patterns, &[]).unwrap_err().reason;
        assert!(reason(&["(a"]).contains("unclosed") || !reason(&["(a"]).is_empty());
        assert!(reason(&[&"a".repeat(513)]).contains("512"));
        assert!(
            reason(&["(a{100}){100}{100}"]).contains("size"),
            "{}",
            reason(&["(a{100}){100}{100}"])
        );
        assert!(reason(&[".*"]).contains("everything"));
        assert!(reason(&["a"; 33]).contains("32"));
    }

    #[test]
    fn long_lines_are_cut_between_characters() {
        let line = "é".repeat(1000);
        assert_eq!(bounded(&line).len(), 512);
        let line = format!("a{line}");
        assert_eq!(bounded(&line).len(), 511);
    }
}
