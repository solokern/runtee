//! Bounded line reading, escape removal and clipping.

#![forbid(unsafe_code)]

use std::{
    borrow::Cow,
    io::{self, BufRead},
};

/// Bytes kept of one line. Compiler command lines can run to megabytes.
pub(crate) const LINE_CAP: usize = 8 * 1024;

/// Calls `each` for every line and returns how many there were.
///
/// Memory use is fixed, whatever the input holds. A bare carriage return redraws the line, as
/// progress bars do, so only the last redraw is kept.
pub(crate) fn for_each_line(
    mut input: impl BufRead,
    mut each: impl FnMut(&[u8]),
) -> io::Result<u64> {
    let mut partial = Partial::default();
    let mut lines = 0;
    loop {
        let chunk = match input.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if chunk.is_empty() {
            break;
        }
        let mut used = 0;
        for piece in chunk.split_inclusive(|b| *b == b'\n') {
            used += piece.len();
            let Some(whole) = piece.strip_suffix(b"\n") else {
                partial.push(piece);
                break;
            };
            lines += 1;
            if partial.open || whole.contains(&b'\r') || whole.len() > LINE_CAP {
                partial.push(whole);
                each(&partial.line);
                partial = Partial {
                    line: std::mem::take(&mut partial.line),
                    ..Partial::default()
                };
                partial.line.clear();
            } else {
                each(whole);
            }
        }
        input.consume(used);
    }
    if partial.open {
        lines += 1;
        each(&partial.line);
    }
    Ok(lines)
}

/// A line that arrives in several chunks.
#[derive(Default)]
struct Partial {
    line: Vec<u8>,
    open: bool,
    /// A carriage return was seen. What follows replaces the line, unless nothing follows.
    redraw: bool,
}

impl Partial {
    fn push(&mut self, piece: &[u8]) {
        self.open = true;
        for (i, part) in piece.split(|b| *b == b'\r').enumerate() {
            self.redraw |= i > 0;
            if part.is_empty() {
                continue;
            }
            if self.redraw {
                self.line.clear();
                self.redraw = false;
            }
            let room = LINE_CAP.saturating_sub(self.line.len());
            self.line.extend(part.iter().take(room));
        }
    }
}

/// The readable text of a line: no escape sequences, no control characters except tabs, and no
/// marks that reorder text on screen.
pub(crate) fn plain(bytes: &[u8]) -> Cow<'_, str> {
    let clean = !bytes.iter().any(|b| b.is_ascii_control() && *b != b'\t');
    // All others that are not shown start with one of these bytes.
    let suspicious = |text: &str| {
        text.bytes().any(|b| matches!(b, 0xc2 | 0xe2))
            && text.chars().any(|c| !is_shown(c) && c != '\t')
    };
    match (clean, std::str::from_utf8(bytes)) {
        (true, Ok(text)) if !suspicious(text) => Cow::Borrowed(text),
        _ => Cow::Owned(strip(&String::from_utf8_lossy(bytes))),
    }
}

fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape(&mut chars),
            '\t' => out.push(c),
            c if is_shown(c) => out.push(c),
            _ => {}
        }
    }
    out
}

fn skip_escape(chars: &mut std::str::Chars<'_>) {
    match chars.next() {
        // CSI, such as colors: up to a letter or one of @[\]^_`{|}~.
        Some('[') => {
            chars.find(|c| ('\x40'..='\x7e').contains(c));
        }
        // OSC, such as links: up to BEL or ESC \.
        Some(']') => {
            while let Some(c) = chars.next() {
                if c == '\x07' || (c == '\x1b' && chars.next().is_some()) {
                    break;
                }
            }
        }
        // Character sets take one more character.
        Some('(' | ')') => {
            chars.next();
        }
        _ => {}
    }
}

/// The first `max` characters, or all of them.
pub(crate) fn start(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let end = text.char_indices().nth(max).map(|(end, _)| end);
    end.and_then(|end| text.get(..end)).unwrap_or(text)
}

/// Makes log text safe and short enough to quote.
///
/// Runs of white space become one space. Control characters and marks that reorder text on screen
/// are dropped. A cut is marked with an ellipsis, and the result has at most `max` characters.
///
/// ```
/// assert_eq!(runtee_core::clip("left:\t 2", 40), "left: 2");
/// assert_eq!(runtee_core::clip("abcdef", 4), "abc…");
/// ```
#[must_use]
pub fn clip(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max));
    let mut count = 0;
    for word in text.split_whitespace() {
        let gap = (count > 0).then_some(' ');
        for c in gap.into_iter().chain(word.chars().filter(|c| is_shown(*c))) {
            if count == max {
                out.pop();
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// Like [`clip`], but a cut never loses the reason of an `NSError`: `... UserInfo={..., reason=...}`
/// puts long paths first, so the middle goes instead.
///
/// ```
/// let error = "Error Domain=A Code=1 UserInfo={sourceURL=file:///a/long/path, reason=No model}";
/// assert_eq!(runtee_core::clip_message(error, 34), "Error Domain=A C… reason=No model}");
/// ```
#[must_use]
pub fn clip_message(text: &str, max: usize) -> String {
    const KEY: &str = "reason=";
    if text.chars().nth(max).is_some()
        && let Some((before, reason)) = text.split_once(KEY)
        && before.chars().nth(max / 2).is_some()
    {
        let start = clip(before, max / 2);
        let rest = clip(&format!("{KEY}{reason}"), max - max / 2 - 1);
        return format!("{start} {rest}");
    }
    clip(text, max)
}

fn is_shown(c: char) -> bool {
    !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(input: &[u8], chunk: usize) -> Vec<String> {
        let mut out = Vec::new();
        let reader = io::BufReader::with_capacity(chunk, input);
        let count = for_each_line(reader, |l| {
            out.push(String::from_utf8_lossy(l).into_owned());
        })
        .unwrap();
        assert_eq!(usize::try_from(count).unwrap(), out.len());
        out
    }

    #[test]
    fn starts() {
        for (text, expected) in [
            ("abc", "abc"),
            ("abcd", "abc"),
            ("äöü", "äöü"),
            ("äöüß", "äöü"),
        ] {
            assert_eq!(start(text, 3), expected);
        }
    }

    #[test]
    fn lines_survive_any_chunking() {
        for chunk in [1, 2, 3, 7, 64] {
            let input = b"a\r\n\n10%\r50%\r100%\nb\nlast";
            assert_eq!(
                lines(input, chunk),
                ["a", "", "100%", "b", "last"],
                "{chunk}"
            );
            assert_eq!(lines(b"50%\r", chunk), ["50%"]);
            assert_eq!(lines(b"\n\n", chunk), ["", ""]);
            assert_eq!(lines(b"", chunk), [] as [String; 0]);
        }
    }

    #[test]
    fn long_lines_are_bounded() {
        let mut input = vec![b'x'; 3_000_000];
        input.extend(b"\nnext\n");
        for chunk in [4096, 8_000_000] {
            let got = lines(&input, chunk);
            assert_eq!((got[0].len(), got[1].as_str()), (LINE_CAP, "next"));
        }
        let mut redraws = b"10%\r".repeat(9000);
        redraws.extend(b"done");
        assert_eq!(lines(&redraws, 4096), ["done"]);
    }

    #[test]
    fn escapes_are_removed() {
        let raw = b"\x1b[1;31merror\x1b[0m: \x1b]8;;http://x\x07a\x1b]8;;\x1b\\\tb\x00\x1b[2K\xff";
        assert_eq!(plain(raw), "error: a\tb\u{fffd}");
        assert_eq!(plain(b"x\x1b"), "x");
        assert_eq!(plain(b"x\x1b[12"), "x");
        assert!(matches!(plain(b"plain\ttext"), Cow::Borrowed(_)));
        assert!(matches!(plain("✔ “café”".as_bytes()), Cow::Borrowed(_)));
    }

    #[test]
    fn marks_that_deceive_a_reader_are_removed() {
        for mark in ('\u{80}'..='\u{9f}')
            .chain('\u{202a}'..='\u{202e}')
            .chain('\u{2066}'..='\u{2069}')
        {
            assert_eq!(plain(format!("a{mark}b").as_bytes()), "ab", "{mark:?}");
        }
    }

    #[test]
    fn a_reason_survives_a_cut() {
        let error = format!(
            "Error Domain=A UserInfo={{a={}, reason=why}}",
            "x".repeat(300)
        );
        let short = clip_message(&error, 100);
        assert!(short.starts_with("Error Domain=A ") && short.ends_with("… reason=why}"));
        assert!(short.chars().count() <= 100);
        let late = format!("{error}{}", "y".repeat(300));
        assert_eq!(clip_message(&late, 100).chars().count(), 100);
        assert_eq!(clip_message(&"x".repeat(9), 5), "xxxx…");
        assert_eq!(clip_message("a reason=b", 50), "a reason=b");
    }

    #[test]
    fn clipping_is_safe_to_print() {
        assert_eq!(clip("héllo", 5), "héllo");
        assert_eq!(clip("héllo!", 5), "héll…");
        assert_eq!(clip("  a \t\n b  ", 9), "a b");
        assert_eq!(clip("a\u{202e}b\u{7}c", 9), "abc");
        assert_eq!(clip("", 5), "");
    }
}
