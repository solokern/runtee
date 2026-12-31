//! Stack frames and assertion diffs, shared by the JavaScript runners and the generic rules.

#![forbid(unsafe_code)]

use super::{Diagnostic, unmark};
use crate::Location;

/// `at f (a.js:1:2)`, `at a.js:1:2`, `at com.shop.Cart.add(Cart.java:5)`, `❯ add a.ts:1:2`.
pub(super) fn frame(text: &str) -> Option<Location> {
    if text.starts_with('❯') {
        let rest = unmark(text);
        // Vitest puts the function in front.
        let place = rest.rsplit_once(' ').map_or(rest, |(_, last)| last);
        return Location::parse(place);
    }
    let rest = text.strip_prefix("at ")?;
    let place = match rest.strip_suffix(')') {
        Some(inner) => inner.rsplit_once('(')?.1,
        None => rest.strip_prefix("async ").unwrap_or(rest),
    };
    Location::parse(place)
}

/// Points an error at the first frame that belongs to the project.
pub(super) fn point(error: &mut Diagnostic, frame: Location) {
    let vague = error.location.as_ref().is_none_or(|l| l.line.is_none());
    if vague && !frame.is_foreign() {
        error.location = Some(frame);
    }
}

/// The lines of a Jest or Vitest failure that show the difference.
pub(super) fn is_difference(text: &str) -> bool {
    let sides = ["- Expected", "+ Received", "- Snapshot"];
    let is_title = sides.iter().any(|title| text.starts_with(title));
    let is_change = text.starts_with("- ") || text.starts_with("+ ");
    let is_value = text.starts_with("Expected") || text.starts_with("Received");
    (is_change && !is_title) || (is_value && text.contains(": "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        for (text, want) in [
            ("at Object.toBe (cart.test.js:6:27)", "cart.test.js:6:27"),
            ("at async file:///a/b.mjs:2:1", "/a/b.mjs:2:1"),
            ("at com.shop.Cart.add(Cart.java:5)", "Cart.java:5"),
            ("❯ total src/cart.js:1:45", "src/cart.js:1:45"),
            ("❯ cart.test.js:7:26", "cart.test.js:7:26"),
        ] {
            assert_eq!(frame(text).unwrap().to_string(), want);
        }
        assert_eq!(frame("at least 3 files"), None);
        assert_eq!(frame("❯ cart (5)"), None);
    }

    #[test]
    fn differences() {
        for text in ["Expected: 9", "Received string: x", "-     3,", "+ 10"] {
            assert!(is_difference(text), "{text}");
        }
        for text in ["- Expected  - 1", "+ Received", "Expected", "Object {"] {
            assert!(!is_difference(text), "{text}");
        }
    }
}
