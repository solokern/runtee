//! Everything without a parser of its own: compilers, linkers, tracebacks, crashes, package
//! managers, and as a last resort lines that merely look like an error.

#![forbid(unsafe_code)]

use super::{
    Claim, Diagnostic, Line, Parser, Rank, Sink, is_echo, is_excerpt, is_program_log,
    python::{self, Traceback},
    stack,
};
use crate::{Location, Runner};

#[derive(Default)]
pub(super) struct Generic {
    block: Option<Block>,
    /// Node prints `/work/a.js:3` a few lines before the error that happened there.
    crash: Option<(Location, u8)>,
}

enum Block {
    Traceback(Traceback),
    /// `TypeError: x`, then frames.
    Exception(Diagnostic),
    /// Below `Undefined symbols for architecture arm64:`.
    Linker,
}

impl Parser for Generic {
    fn runner(&self) -> Runner {
        Runner::Generic
    }

    fn line(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        if let Some(claim) = self.continue_block(line, sink) {
            return claim;
        }
        self.watch_for_crash(line);
        if line.warns && is_warning(line.text) {
            sink.warn(line.text);
            return Claim::Done;
        }
        if !line.alarming || is_excerpt(line.text) || is_program_log(line.text) {
            return Claim::Pass;
        }
        self.header(line, sink)
    }

    fn finish(&mut self, sink: &mut Sink) {
        self.close(sink);
    }
}

impl Generic {
    /// `None` if nothing is open, or if the line starts something new.
    fn continue_block(&mut self, line: &Line<'_>, sink: &mut Sink) -> Option<Claim> {
        let text = line.text;
        match self.block.as_mut()? {
            Block::Traceback(traceback) => {
                if !traceback.is_over(line) {
                    return Some(Claim::Open);
                }
                let place = match self.block.take() {
                    Some(Block::Traceback(traceback)) => traceback.into_place(),
                    _ => None,
                };
                sink.report(Diagnostic::new(Rank::Cause, text).at(place));
                return Some(Claim::Done);
            }
            Block::Exception(error) => {
                if let Some(frame) = stack::frame(text) {
                    stack::point(error, frame);
                }
                if text.starts_with("at ") {
                    return Some(Claim::Open);
                }
            }
            Block::Linker => {
                if let Some(symbol) = text.strip_suffix(", referenced from:") {
                    let symbol = symbol.trim_matches('"').trim_start_matches('_');
                    let message = format!("undefined symbol: {symbol}");
                    sink.report(Diagnostic::new(Rank::Cause, &message));
                }
                if line.indent() > 0 {
                    return Some(Claim::Open);
                }
            }
        }
        self.close(sink);
        None
    }

    fn header(&mut self, line: &Line<'_>, sink: &mut Sink) -> Claim {
        let text = line.text.strip_prefix("##[error]").unwrap_or(line.text);
        if text == python::TITLE {
            self.block = Some(Block::Traceback(Traceback::default()));
            return Claim::Open;
        }
        if text.starts_with("Undefined symbols for ") {
            self.block = Some(Block::Linker);
            return Claim::Open;
        }
        if let Some(error) = compiler(text) {
            sink.report(error);
            return Claim::Done;
        }
        if is_exception(text) {
            let place = self.crash.take().map(|(place, _)| place);
            let error = Diagnostic::new(Rank::Named, text).at(place);
            self.block = Some(Block::Exception(error));
            return Claim::Open;
        }
        let Some(error) = package_manager(text).or_else(|| loose(text)) else {
            return Claim::Pass;
        };
        sink.report(error);
        Claim::Done
    }

    fn watch_for_crash(&mut self, line: &Line<'_>) {
        self.crash = self.crash.take().filter(|(_, left)| *left > 0);
        if let Some((_, left)) = &mut self.crash {
            *left -= 1;
        }
        let raw = line.raw;
        let is_place = (raw.starts_with('/') || raw.starts_with("file://"))
            && raw.ends_with(|c: char| c.is_ascii_digit());
        if is_place && let Some(place) = Location::parse(raw).filter(|l| l.column.is_none()) {
            self.crash = Some((place, 6));
        }
    }

    fn close(&mut self, sink: &mut Sink) {
        match self.block.take() {
            Some(Block::Exception(error)) => sink.report(error),
            Some(Block::Traceback(_) | Block::Linker) | None => {}
        }
    }
}

/// `main.c:2:7: error: text`, `Cart.cs(3,5): error CS1002: text`, `clang: error: text`.
fn compiler(text: &str) -> Option<Diagnostic> {
    let marks = [": fatal error: ", ": error: ", ": error "];
    let (place, message) = marks.iter().find_map(|mark| text.split_once(mark))?;
    if let Some(location) = Location::parse(place) {
        return Some(Diagnostic::new(Rank::Cause, message).at(Some(location)));
    }
    let is_tool = !place.contains(' ') && !place.is_empty();
    let rank = if is_echo(message) {
        Rank::Echo
    } else {
        Rank::Named
    };
    is_tool.then(|| Diagnostic::new(rank, text))
}

/// `TypeError: x is not a function`, `java.lang.IllegalStateException: x`
fn is_exception(text: &str) -> bool {
    text.split_once(": ").is_some_and(|(head, _)| {
        !head.contains(' ') && (head.ends_with("Error") || head.ends_with("Exception"))
    })
}

fn is_warning(text: &str) -> bool {
    let starts = ["warning: ", "npm warn ", "npm WARN "];
    let found = text.contains(": warning: ") || starts.iter().any(|s| text.starts_with(s));
    found && !is_excerpt(text)
}

/// npm, pnpm, yarn and make mostly report that something else failed.
fn package_manager(text: &str) -> Option<Diagnostic> {
    let npm = text
        .strip_prefix("npm error")
        .or_else(|| text.strip_prefix("npm ERR!"));
    let rank = if let Some(rest) = npm {
        // Only sentences such as `Missing script: "x"` are of interest.
        let starts = [
            "code",
            "path",
            "command",
            "errno",
            "A complete log",
            "To see",
            "Lifecycle",
        ];
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        let dull = rest.is_empty() || rest.starts_with(' ') || rest.contains("ELIFECYCLE");
        if dull || starts.iter().any(|s| rest.starts_with(s)) {
            Rank::Echo
        } else {
            Rank::Named
        }
    } else if text.starts_with("ERR_PNPM_") {
        Rank::Named
    } else if (text.starts_with("make") && text.contains("*** ")) || text.contains("ELIFECYCLE") {
        Rank::Echo
    } else {
        return None;
    };
    Some(Diagnostic::new(rank, text))
}

/// No known format, but it starts like an error or holds a phrase that is hard to misread.
fn loose(text: &str) -> Option<Diagnostic> {
    const STARTS: [&str; 7] = [
        "error:",
        "error ",
        "fatal:",
        "fatal error:",
        "panic:",
        "failed:",
        "runtee: error:",
    ];
    const PHRASES: [&str; 6] = [
        "command not found",
        "no such file or directory",
        "permission denied",
        "segmentation fault",
        "undefined reference to",
        "cannot find module",
    ];
    if is_echo(text) {
        return Some(Diagnostic::new(Rank::Echo, text));
    }
    let start: String = text.chars().take(400).collect();
    let start = start.to_ascii_lowercase();
    let is_marked = text.starts_with(['✖', '✗', '❌', '×']) && start.contains("failed");
    let found = is_marked
        || STARTS.iter().any(|s| start.starts_with(s))
        || PHRASES.iter().any(|p| start.contains(p));
    found.then(|| Diagnostic::new(Rank::Loose, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compilers() {
        let read = |text| compiler(text).map(|e| (e.location.map(|l| l.to_string()), e.message));
        for (text, place, message) in [
            ("main.c:2:7: error: no 'y'", "main.c:2:7", "no 'y'"),
            (
                "a.py:3: error: Bad type  [arg]",
                "a.py:3",
                "Bad type  [arg]",
            ),
            (
                "a/C.cs(3,5): error CS1002: ; expected",
                "a/C.cs:3:5",
                "CS1002: ; expected",
            ),
            (
                "x.c:1:10: fatal error: 'y.h' file not found",
                "x.c:1:10",
                "'y.h' file not found",
            ),
        ] {
            assert_eq!(read(text), Some((Some(place.into()), message.into())));
        }
        let tool = compiler("clang: error: linker command failed with exit code 1").unwrap();
        assert_eq!((tool.rank, tool.location), (Rank::Echo, None));
        assert!(compiler("see the docs: error: is a word").is_none());
    }

    #[test]
    fn harmless_lines() {
        for text in [
            "0 errors",
            "Compiling error-chain v0.12",
            "✔ no failed checks",
            "errors.rs",
        ] {
            assert!(loose(text).is_none(), "{text}");
            assert!(!is_exception(text), "{text}");
        }
    }
}
