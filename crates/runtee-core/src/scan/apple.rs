//! What Apple's frameworks print: errors with a dump of objects below them, and uncaught
//! exceptions. XCTest quotes the same dumps.

#![forbid(unsafe_code)]

use super::{Diagnostic, Line, Rank, generic};

/// Entity descriptions are long, but not this long. Beyond it, a brace is missing.
const MAX_LINES: u32 = 200;

/// Settings of a store. They come before the reason, and say nothing about it.
const SETTINGS: [&str; 6] = [
    "storeType",
    "configuration",
    "userInfo",
    "URL",
    "options",
    "annotation",
];

/// An error that goes on in the lines below it:
///
/// ```text
/// CoreData: error: addPersistentStoreWithType:...: returned error NSCocoaErrorDomain (134140)
/// CoreData: error: userInfo:
/// CoreData: error:     sourceModel : (<NSManagedObjectModel: 0x944800820>) isEditable 0, entities {
///     Item = "(<NSEntityDescription: 0x945530240>) name Item, ...
/// }
/// CoreData: error:     reason : Can't find or automatically infer mapping model for migration
/// CoreData: error: storeType: SQLite
/// ```
pub(super) struct Dump {
    error: Diagnostic,
    /// `CoreData: `, in front of most lines that a framework logs.
    prefix: Option<String>,
    /// Braces that are still open.
    depth: i32,
    lines: u32,
}

impl Dump {
    /// Below `CoreData: error: ...`.
    pub(super) fn logged(error: Diagnostic) -> Self {
        let name = error.message.split_once(": ").map(|(name, _)| name);
        Self {
            prefix: name.map(|name| format!("{name}: ")),
            depth: braces(&error.message).max(0),
            error,
            lines: 0,
        }
    }

    /// Below an error that quotes an `NSError`, if its `UserInfo={` does not end on that line.
    pub(super) fn quoted(error: Diagnostic) -> Self {
        let quotes = error.message.contains("UserInfo={");
        Self {
            depth: if quotes { braces(&error.message) } else { 0 },
            error,
            prefix: None,
            lines: 0,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.depth > 0
    }

    /// False if the line is no longer part of the dump.
    pub(super) fn takes(&mut self, line: &Line<'_>) -> bool {
        self.lines += 1;
        let text = line.text;
        if text.is_empty() || self.lines > MAX_LINES || starts_anew(line) {
            return false;
        }
        let logged = self.prefix.as_ref().and_then(|p| text.strip_prefix(p));
        let body = if let Some(logged) = logged {
            let Some((level, body)) = logged.split_once(':') else {
                return false;
            };
            // What belongs to the error is indented, and its settings are not.
            let is_child = body.starts_with(" \t") || body.starts_with("  ");
            let body = body.trim();
            let is_next = level == "error" && !is_child && !body.is_empty() && !is_setting(body);
            if is_next || !matches!(level, "error" | "annotation") {
                return false;
            }
            body
        } else {
            let is_value = self.prefix.is_some() && line.indent() > 0;
            let goes_on = self.is_open() || is_value || text.starts_with(['}', ')']);
            if !goes_on && !is_setting(text) {
                return false;
            }
            text
        };
        self.depth = (self.depth + braces(body)).max(0);
        if let Some(reason) = reason(body) {
            self.error.add_detail(reason);
        }
        true
    }

    pub(super) fn into_error(self) -> Diagnostic {
        self.error
    }
}

/// The part of a line that says what went wrong, if any does.
fn reason(text: &str) -> Option<&str> {
    let keys = [
        "reason=",
        "reason :",
        "reason:",
        "reason =",
        "Error Domain=",
        "NSSQLiteErrorDomain",
        "NSLocalizedDescription",
        "NSLocalizedFailureReason",
    ];
    let first = keys.iter().filter_map(|key| text.find(key)).min()?;
    text.get(first..)
}

/// `storeType: SQLite` or `storeType=SQLite`
fn is_setting(text: &str) -> bool {
    let rest = SETTINGS.iter().find_map(|name| text.strip_prefix(name));
    rest.is_some_and(|rest| rest.trim_start().starts_with([':', '=']))
}

fn starts_anew(line: &Line<'_>) -> bool {
    let ends = ["Test Case '", "Test case '", "Test Suite '"];
    ends.iter().any(|end| line.text.starts_with(end)) || generic::names_a_place(line)
}

fn braces(text: &str) -> i32 {
    text.bytes().fold(0, |depth, byte| match byte {
        b'{' => depth + 1,
        b'}' => depth - 1,
        _ => depth,
    })
}

/// `CoreData: error: x`: a framework says so while the program runs, which may well recover.
/// Command-line tools have names in lower case.
pub(super) fn is_framework(name: &str) -> bool {
    let is_name = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'_' | b'-');
    name.starts_with(|c: char| c.is_ascii_uppercase()) && name.bytes().all(is_name)
}

/// `*** Terminating app due to uncaught exception 'NSRangeException', reason: '...'`. Depending on
/// where the output goes, the date and the name of the process come first.
pub(super) fn crash(text: &str) -> Option<Diagnostic> {
    let at = text.find("*** Terminating app due to uncaught exception ")?;
    let message = text.get(at..)?.trim_start_matches("*** ");
    Some(Diagnostic::new(Rank::Cause, message))
}

/// The reason may take several lines. The call stack comes after it.
pub(super) fn ends_crash(text: &str) -> bool {
    text.is_empty() || text.starts_with("*** ") || text == "("
}
