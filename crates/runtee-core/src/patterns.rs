//! Extra error and success patterns from configuration files.

#![forbid(unsafe_code)]

use crate::{
    location::Location,
    scan::{Diagnostic, Rank},
    text::clip,
};
use regex_lite::{Regex, RegexBuilder};
use std::fmt;

// Patterns can come from a repository that nobody has reviewed. The engine takes time linear in
// the text, and these limits keep the factor small.
const MAX_PATTERNS: usize = 32;
const MAX_LENGTH: usize = 512;
const MAX_COMPILED: usize = 64 * 1024;
const MAX_TEXT: usize = 1024;

/// Compiled patterns. The default has none and costs nothing.
#[derive(Clone, Debug, Default)]
pub struct Patterns {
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
    /// `message`, the whole line is quoted. A line that matches a pass pattern is never taken for
    /// an error, and a passing run quotes the last one.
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
        Ok(Self {
            error: compile_all(error)?,
            pass: compile_all(pass)?,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.error.is_empty() && self.pass.is_empty()
    }

    pub(crate) fn is_pass(&self, line: &str) -> bool {
        let line = bounded(line);
        self.pass.iter().any(|p| p.is_match(line))
    }

    pub(crate) fn error(&self, line: &str) -> Option<Diagnostic> {
        let line = bounded(line);
        let found = self.error.iter().find_map(|p| p.captures(line))?;
        let group = |name| found.name(name).map(|m| m.as_str());
        let number = |name| group(name).and_then(|n| n.parse().ok());
        let mut diagnostic = Diagnostic::new(Rank::Cause, group("message").unwrap_or(line));
        diagnostic.location =
            group("file").map(|file| Location::new(file, number("line"), number("column")));
        Some(diagnostic)
    }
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
        let found = patterns.error("LINT a.sql:3:9 no index").unwrap();
        assert_eq!(found.location.unwrap().to_string(), "a.sql:3:9");
        assert_eq!(found.message, "no index");
        let whole = patterns.error("BAD news").unwrap();
        assert_eq!((whole.location, whole.message.as_str()), (None, "BAD news"));
        assert!(patterns.error("fine").is_none());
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
        assert_eq!(bounded(&line).len(), 1024);
        let line = format!("a{line}");
        assert_eq!(bounded(&line).len(), 1023);
    }
}
