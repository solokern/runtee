//! Test totals, and how tools spell them.

#![forbid(unsafe_code)]

/// Test totals of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tests {
    /// Tests that passed. `None` if the tool does not say, like `go test` without `-v`.
    pub passed: Option<u64>,
    /// Tests that failed or could not run.
    pub failed: u64,
    /// Tests that were skipped, ignored or left for later.
    pub skipped: u64,
}

impl Tests {
    pub(super) const NONE: Self = Self {
        passed: Some(0),
        failed: 0,
        skipped: 0,
    };
    pub(super) const PASSED: Self = Self {
        passed: Some(1),
        ..Self::NONE
    };
    pub(super) const FAILED: Self = Self {
        failed: 1,
        ..Self::NONE
    };
    pub(super) const SKIPPED: Self = Self {
        skipped: 1,
        ..Self::NONE
    };

    #[must_use]
    pub(super) fn plus(self, other: Self) -> Self {
        Self {
            passed: self.passed.zip(other.passed).map(|(a, b)| a + b),
            failed: self.failed + other.failed,
            skipped: self.skipped + other.skipped,
        }
    }

    /// Reads `4 passed; 2 failed; 1 ignored`, with any of `,;|` in between.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut total = Self::NONE;
        let mut found = false;
        for (count, word) in counts(text) {
            let (passed, failed, skipped) = match word {
                "passed" | "xpassed" | "flaky" => (count, 0, 0),
                "failed" | "error" | "errors" | "timed" => (0, count, 0),
                "skipped" | "ignored" | "todo" | "xfailed" | "deselected" => (0, 0, count),
                _ => continue,
            };
            found = true;
            total = total.plus(Self {
                passed: Some(passed),
                failed,
                skipped,
            });
        }
        found.then_some(total)
    }
}

/// `3 passed, 1 warning` gives `(3, "passed")` and `(1, "warning")`.
pub(super) fn counts(text: &str) -> impl Iterator<Item = (u64, &str)> {
    text.split([',', ';', '|']).filter_map(|part| {
        let (count, word) = part.trim().split_once(' ')?;
        let word = word.trim_start().split([' ', '(']).next()?;
        Some((count.parse().ok()?, word))
    })
}

/// The number right before `word`, as in `with 2 failures`.
pub(super) fn before(text: &str, word: &str) -> Option<u64> {
    let (head, _) = text.split_once(word)?;
    head.trim_end().rsplit([' ', '(']).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings() {
        let parse = |text| Tests::parse(text).map(|t| (t.passed, t.failed, t.skipped));
        for (text, want) in [
            ("4 passed; 2 failed; 1 ignored; 0 measured", (4, 2, 1)),
            ("1 failed | 47 passed | 2 skipped (50)", (47, 1, 2)),
            ("1 failed, 2 xfailed, 1 error, 3 xpassed", (3, 2, 2)),
            ("48 tests run: 47 passed (1 slow), 1 timed out", (47, 1, 0)),
        ] {
            let text = text.rsplit_once(": ").map_or(text, |(_, t)| t);
            assert_eq!(parse(text), Some((Some(want.0), want.1, want.2)), "{text}");
        }
        assert_eq!(parse("compiled 3 files"), None);
    }

    #[test]
    fn unknown_stays_unknown() {
        let unknown = Tests {
            passed: None,
            ..Tests::FAILED
        };
        assert_eq!(unknown.plus(Tests::PASSED).passed, None);
        assert_eq!(unknown.plus(Tests::FAILED).failed, 2);
    }

    #[test]
    fn numbers_before_words() {
        assert_eq!(
            before("with 1 test skipped and 2 failures (0 x)", " failure"),
            Some(2)
        );
        assert_eq!(before("problems (5 errors, 1 warning)", " errors"), Some(5));
        assert_eq!(before("many failures", " failure"), None);
    }
}
