//! `file:line:column`, as every tool writes it a little differently.

#![forbid(unsafe_code)]

use std::{fmt, path::Path};

/// A place in a source file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    /// The path as the tool printed it, without a leading `./`.
    pub file: String,
    /// The line, counted from 1. Some tools only name the file.
    pub line: Option<u32>,
    /// The column, counted from 1.
    pub column: Option<u32>,
}

/// Parts of paths that belong to a toolchain or a dependency.
const FOREIGN: [&str; 11] = [
    "node_modules/",
    "node:",
    "<anonymous>",
    "/rustc/",
    "/.cargo/registry/",
    "/rustdoctest",
    "site-packages/",
    "/lib/python3",
    "/usr/local/go/",
    "/go/pkg/mod/",
    "<frozen ",
];

impl Location {
    pub(crate) fn new(file: &str, line: Option<u32>, column: Option<u32>) -> Self {
        let file = file.trim();
        let file = file.strip_prefix("./").unwrap_or(file).to_owned();
        Self { file, line, column }
    }

    /// Reads `file:12`, `file:12:5` and `file(12,5)`. The file name may contain spaces.
    ///
    /// ```
    /// use runtee_core::Location;
    ///
    /// let place = Location::parse("src/my app/a.ts(12,5)").unwrap();
    /// assert_eq!((place.file.as_str(), place.line), ("src/my app/a.ts", Some(12)));
    /// assert!(Location::parse("http://localhost:80").is_none());
    /// ```
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_end_matches(':');
        let text = text.strip_prefix("file://").unwrap_or(text);
        let (file, line, column) = if let Some(inner) = text.strip_suffix(')') {
            let (file, at) = inner.rsplit_once('(')?;
            let (line, column) = at.split_once(',').unwrap_or((at, ""));
            (file, number(line)?, number(column))
        } else {
            let (rest, last) = text.rsplit_once(':')?;
            let last = number(last)?;
            match rest.rsplit_once(':').map(|(f, l)| (f, number(l))) {
                Some((file, Some(line))) => (file, line, Some(last)),
                _ => (rest, last, None),
            }
        };
        let name = file.rsplit('/').next()?;
        let plausible = file.len() < 1024
            && !file.contains("://")
            && (file.contains('/') || name.contains('.'))
            && name.chars().any(char::is_alphabetic);
        plausible.then(|| Self::new(file, Some(line), column))
    }

    /// Code that the project does not own is a poor place to point at.
    pub(crate) fn is_foreign(&self) -> bool {
        FOREIGN.iter().any(|part| self.file.contains(part))
    }

    pub(crate) fn has_extension(&self, extension: &str) -> bool {
        Path::new(&self.file)
            .extension()
            .is_some_and(|e| e == extension)
    }

    /// The same place, relative to `base` if it lies below it.
    #[must_use]
    pub fn relative_to(&self, base: &str) -> Self {
        let inside = self.file.strip_prefix(base.trim_end_matches('/'));
        let file = inside.and_then(|f| f.strip_prefix('/'));
        Self {
            file: file.unwrap_or(&self.file).to_owned(),
            ..*self
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.file)?;
        for number in [self.line, self.column].into_iter().flatten() {
            write!(f, ":{number}")?;
        }
        Ok(())
    }
}

/// Digits only: `parse` alone would accept `+5`.
fn number(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_forms() {
        for (text, want) in [
            ("a.ts(1,7)", "a.ts:1:7"),
            ("/My App/A.swift:3:9:", "/My App/A.swift:3:9"),
            ("./src/x.rs:4", "src/x.rs:4"),
            ("file:///a/b.mjs:2:1", "/a/b.mjs:2:1"),
            ("Main.java:5", "Main.java:5"),
        ] {
            assert_eq!(Location::parse(text).unwrap().to_string(), want);
        }
    }

    #[test]
    fn things_that_are_not_places() {
        for text in [
            "",
            "12:30",
            "Time: 3",
            "http://localhost:80",
            "10:20:30",
            "2026-12-31 10:20",
            "x.rs",
            "x.rs:+4",
            "f(x)",
            "é:",
        ] {
            assert_eq!(Location::parse(text), None, "{text}");
        }
    }

    #[test]
    fn only_paths_below_the_base_become_relative() {
        let relative = |file: &str| Location::new(file, Some(1), None).relative_to("/work").file;
        assert_eq!(relative("/work/a b/x.rs"), "a b/x.rs");
        assert_eq!(relative("/workshop/x.rs"), "/workshop/x.rs");
        assert_eq!(relative("x.rs"), "x.rs");
    }
}
