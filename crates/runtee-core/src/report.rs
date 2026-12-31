//! Decides whether a run counts as passed, and what fits into a few lines.

#![forbid(unsafe_code)]

use crate::{Diagnostic, Outcome, Rank, Summary};

/// The status line and the log line are always there.
const FIXED_LINES: usize = 2;
/// A command that hangs says where in its last lines, not in its errors.
const TIMEOUT_TAIL: usize = 3;

/// A run and what its log says.
#[derive(Clone, Debug)]
pub struct Report {
    /// How the command ended. `None` for a log from somewhere else.
    pub outcome: Option<Outcome>,
    /// What the log says.
    pub summary: Summary,
}

/// How much of a [`Report`] to show. Every field but `hidden_errors` stands for lines of text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// The first this many [`Report::notes`].
    pub notes: usize,
    /// The first this many errors, one line each.
    pub errors: usize,
    /// The first this many errors may add one line with their details, if they have any.
    pub detailed: usize,
    /// Distinct errors that do not fit. Worth a line if `errors` is above 1 or room was left.
    pub hidden_errors: u64,
    /// Whether there is a line to say so.
    pub mentions_hidden: bool,
    /// The last this many lines of [`Summary::tail`].
    pub tail: usize,
    /// Whether there is a line to introduce them.
    pub tail_title: bool,
}

impl Report {
    /// The exit code decides. Without one, the errors in the log do.
    #[must_use]
    pub fn ok(&self) -> bool {
        if let Some(outcome) = &self.outcome {
            return outcome.exit_code == 0;
        }
        // Test totals vouch for a run, so lines that merely look like errors do not count then.
        let worst = match self.summary.tests {
            Some(_) => Rank::Named,
            None => Rank::Echo,
        };
        self.failed_tests() == 0 && !self.summary.errors.iter().any(|e| e.rank <= worst)
    }

    fn failed_tests(&self) -> u64 {
        self.summary.tests.map_or(0, |t| t.failed)
    }

    /// Contradictions that a reader should know about.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        let failed = self.failed_tests();
        if failed == 0 || !self.ok() {
            return Vec::new();
        }
        let s = if failed == 1 { "" } else { "s" };
        // Usually `cmd | tee` or `cmd || true` inside a script.
        vec![format!(
            "note: exit code 0, but the log reports {failed} failed test{s}"
        )]
    }

    /// Distinct errors, shown or not. A passing run has none, even if its log quotes some. See
    /// also [`Summary::errors_uncounted`].
    #[must_use]
    pub fn error_count(&self) -> u64 {
        if self.ok() {
            return 0;
        }
        self.summary.errors.len() as u64 + self.summary.errors_dropped
    }

    /// Fits the report into `max_lines` lines, two of which are the status and the log path.
    #[must_use]
    pub fn layout(&self, max_lines: usize) -> Layout {
        let mut room = max_lines.saturating_sub(FIXED_LINES).max(1);
        let mut layout = Layout {
            notes: self.notes().len().min(room),
            ..Layout::default()
        };
        room -= layout.notes;
        let tail = self.summary.tail.len();
        if self.ok() {
            let says_nothing = self.summary.tests.is_none() && self.summary.pass_line.is_none();
            layout.tail = usize::from(says_nothing).min(room).min(tail);
            return layout;
        }
        if self.summary.errors.is_empty() {
            layout.tail_title = room > 1 && tail > 0;
            layout.tail = tail.min(room - usize::from(layout.tail_title));
            return layout;
        }
        let timed_out = self.outcome.is_some_and(|o| o.timed_out);
        if timed_out && tail > 0 && room > TIMEOUT_TAIL + 2 {
            layout.tail = tail.min(TIMEOUT_TAIL);
            layout.tail_title = true;
            room -= layout.tail + 1;
        }
        self.fit_errors(room, &mut layout);
        layout
    }

    fn fit_errors(&self, room: usize, layout: &mut Layout) {
        let errors = &self.summary.errors;
        let has_detail = |e: &Diagnostic| !e.detail.is_empty();
        // The first error is the one to fix, so its details come before a long list of others.
        let reserved = usize::from(room > 2 && errors.first().is_some_and(has_detail));
        let free = room - reserved;
        let total = self.error_count();
        let all_fit = total <= free as u64;
        layout.mentions_hidden = !all_fit && free > 1;
        layout.errors = errors.len().min(free - usize::from(layout.mentions_hidden));
        layout.hidden_errors = total - layout.errors as u64;
        let mut left = room - layout.errors - usize::from(layout.mentions_hidden);
        for error in errors.iter().take(layout.errors) {
            if has_detail(error) {
                if left == 0 {
                    break;
                }
                left -= 1;
            }
            layout.detailed += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tests;
    use std::time::Duration;

    fn report(exit_code: i32, errors: usize, with_detail: bool) -> Report {
        let error = |i| {
            let mut error = Diagnostic::new(Rank::Cause, &format!("problem {i}"));
            error.detail.extend(with_detail.then(|| "why".to_owned()));
            error
        };
        Report {
            outcome: Some(Outcome {
                exit_code,
                signal: None,
                timed_out: exit_code == 124,
                duration: Duration::ZERO,
            }),
            summary: Summary {
                errors: (0..errors).map(error).collect(),
                tail: vec!["line".into(); 10],
                ..Summary::default()
            },
        }
    }

    fn lines(report: &Report, max: usize) -> usize {
        let layout = report.layout(max);
        let shown = report.summary.errors.iter().take(layout.detailed);
        FIXED_LINES
            + layout.notes
            + layout.errors
            + shown.filter(|e| !e.detail.is_empty()).count()
            + usize::from(layout.mentions_hidden)
            + usize::from(layout.tail_title)
            + layout.tail
    }

    #[test]
    fn never_more_lines_than_asked() {
        for code in [0, 1, 124] {
            for errors in [0, 1, 2, 5, 12, 13, 14, 90] {
                for detail in [false, true] {
                    for max in 3..40 {
                        let report = report(code, errors, detail);
                        let lines = lines(&report, max);
                        assert!(lines <= max, "{lines} > {max}: {:?}", report.layout(max));
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_list_fills_the_space() {
        assert_eq!(lines(&report(1, 90, false), 15), 15);
        let layout = report(1, 90, true).layout(15);
        assert_eq!((layout.errors, layout.detailed), (11, 1));
        assert_eq!(layout.hidden_errors, 79);
        let layout = report(1, 3, true).layout(15);
        assert_eq!((layout.errors, layout.detailed), (3, 3));
        assert!(!layout.mentions_hidden);
    }

    #[test]
    fn a_timeout_shows_where_it_hung() {
        let layout = report(124, 2, false).layout(15);
        assert_eq!((layout.errors, layout.tail), (2, TIMEOUT_TAIL));
    }

    #[test]
    fn swallowed_exit_codes_are_called_out() {
        let mut report = report(0, 1, false);
        report.summary.tests = Some(Tests {
            passed: Some(3),
            failed: 2,
            skipped: 0,
        });
        assert!(report.ok());
        assert_eq!(report.error_count(), 0);
        assert!(report.notes()[0].contains("2 failed tests"));
    }

    #[test]
    fn a_foreign_log_is_judged_by_its_errors() {
        let mut report = report(0, 1, false);
        report.outcome = None;
        assert!(!report.ok());
        report.summary.errors[0].rank = Rank::Loose;
        assert!(!report.ok());
        report.summary.tests = Some(Tests {
            passed: Some(3),
            failed: 0,
            skipped: 0,
        });
        assert!(report.ok());
    }
}
