//! Decides whether a run counts as passed, and what fits into a few lines.

#![forbid(unsafe_code)]

use crate::{Diagnostic, Outcome, Rank, Summary, clip};

/// The status line and the log line are always there.
const FIXED_LINES: usize = 2;
/// A command that hangs says where in its last lines, not in its errors.
const TIMEOUT_TAIL: usize = 3;
/// Characters of an error that a note quotes.
const NOTE_QUOTE: usize = 160;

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
    /// Whether there is a line for [`Summary::pass_line`].
    pub pass_line: bool,
}

impl Report {
    /// The exit code decides. Without one, the built-in rules judge the log.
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
        self.failed_tests() == 0 && self.summary.evidence.is_none_or(|e| e > worst)
    }

    fn failed_tests(&self) -> u64 {
        self.summary.tests.map_or(0, |t| t.failed)
    }

    /// Usually `cmd | tee` or `cmd || true` inside a script.
    fn is_swallowed(&self) -> bool {
        self.ok() && self.failed_tests() > 0
    }

    /// Contradictions and gaps that a reader should know about.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        let summary = &self.summary;
        let mut notes = Vec::new();
        if self.is_swallowed() {
            let failed = plural(self.failed_tests(), "failed test");
            notes.push(format!("note: exit code 0, but the log reports {failed}"));
        } else if self.ok() {
            for (rank, what) in [
                (Rank::Logged, "a framework logged an error"),
                (Rank::Custom, "a line matches error_patterns"),
            ] {
                let mut found = summary.errors.iter().filter(|e| e.rank == rank);
                let Some(first) = found.next() else { continue };
                let more = match found.count() {
                    0 => String::new(),
                    n => format!(" (+{n} more)"),
                };
                let place = first.location.as_ref().map(|l| format!("{l}: "));
                let place = place.unwrap_or_default();
                let quote = clip(&format!("{place}{}", first.message), NOTE_QUOTE);
                notes.push(format!("note: passed, but {what}{more}: {quote}"));
            }
        } else if summary.excused > 0 && summary.errors.is_empty() {
            let lines = plural(summary.excused, "line");
            notes.push(format!(
                "note: pass_patterns leave out {lines} that may explain the failure"
            ));
        }
        if summary.patterns_gave_up {
            notes.push(
                "note: matching error_patterns and pass_patterns took too long, so not all lines were tried"
                    .to_owned(),
            );
        }
        notes
    }

    /// Distinct errors, shown or not. A passing run has none, even if its log quotes some, unless
    /// the log reports failed tests. See also [`Summary::errors_uncounted`].
    #[must_use]
    pub fn error_count(&self) -> u64 {
        if self.ok() && !self.is_swallowed() {
            return 0;
        }
        self.summary.errors.len() as u64 + self.summary.errors_dropped
    }

    /// Fits the report into `max_lines` lines, two of which are the status and the log path.
    #[must_use]
    pub fn layout(&self, max_lines: usize) -> Layout {
        let mut room = max_lines.saturating_sub(FIXED_LINES);
        let has_errors = self.error_count() > 0;
        // Nothing explains a failure better than the first error.
        let for_error = usize::from(!self.ok() && has_errors);
        let mut layout = Layout {
            notes: self.notes().len().min(room.saturating_sub(for_error)),
            ..Layout::default()
        };
        room -= layout.notes;
        let tail = self.summary.tail.len();
        if self.ok() && !has_errors {
            layout.pass_line = room > 0 && self.summary.pass_line.is_some();
            let says_nothing = self.summary.tests.is_none() && !layout.pass_line;
            layout.tail = usize::from(says_nothing).min(room).min(tail);
            return layout;
        }
        if !has_errors {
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
        if room == 0 {
            layout.hidden_errors = self.error_count();
            return;
        }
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

fn plural(count: u64, what: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {what}{s}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tests;
    use std::time::Duration;

    const FAILED: Tests = Tests {
        passed: Some(3),
        failed: 2,
        skipped: 0,
    };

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
            + usize::from(layout.pass_line)
    }

    #[test]
    fn never_more_lines_than_asked() {
        for code in [0, 1, 124] {
            for errors in [0, 1, 2, 5, 12, 13, 14, 90] {
                for detail in [false, true] {
                    for max in FIXED_LINES..40 {
                        let mut report = report(code, errors, detail);
                        report.summary.patterns_gave_up = max % 2 == 0;
                        report.summary.pass_line = (max % 3 == 0).then(|| "fine".to_owned());
                        report.summary.tests = (max % 5 == 0).then_some(FAILED);
                        let lines = lines(&report, max);
                        assert!(lines <= max, "{lines} > {max}: {:?}", report.layout(max));
                    }
                }
            }
        }
    }

    #[test]
    fn no_room_means_nothing() {
        for max in 0..=FIXED_LINES {
            let layout = report(1, 3, true).layout(max);
            let nothing = Layout {
                hidden_errors: 3,
                ..Layout::default()
            };
            assert_eq!(layout, nothing, "{max}");
            assert_eq!(report(0, 0, false).layout(max), Layout::default(), "{max}");
        }
    }

    #[test]
    fn the_first_error_comes_before_any_note() {
        let mut report = report(1, 3, false);
        report.summary.patterns_gave_up = true;
        let layout = report.layout(3);
        assert_eq!((layout.notes, layout.errors), (0, 1));
        let layout = report.layout(4);
        assert_eq!((layout.notes, layout.errors), (1, 1));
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
        let mut report = report(0, 3, false);
        assert_eq!((report.error_count(), report.layout(15).errors), (0, 0));
        report.summary.tests = Some(FAILED);
        assert!(report.ok());
        assert!(report.notes()[0].contains("2 failed tests"));
        assert_eq!(report.error_count(), 3);
        let layout = report.layout(15);
        assert_eq!((layout.notes, layout.errors), (1, 3));
        assert_eq!(report.layout(3).notes, 1);
    }

    #[test]
    fn a_foreign_log_is_judged_by_the_built_in_rules() {
        let mut report = report(0, 1, false);
        report.outcome = None;
        for (evidence, without_tests, with_tests) in [
            (None, true, true),
            (Some(Rank::Echo), false, true),
            (Some(Rank::Loose), false, true),
            (Some(Rank::Logged), false, true),
            (Some(Rank::Named), false, false),
            (Some(Rank::Cause), false, false),
        ] {
            report.summary.evidence = evidence;
            report.summary.tests = None;
            assert_eq!(report.ok(), without_tests, "{evidence:?}");
            report.summary.tests = Some(Tests {
                failed: 0,
                ..FAILED
            });
            assert_eq!(report.ok(), with_tests, "{evidence:?}");
        }
    }

    #[test]
    fn a_passing_run_mentions_what_a_framework_logged() {
        let mut report = report(0, 3, false);
        report.summary.errors[0].rank = Rank::Custom;
        report.summary.errors[1].rank = Rank::Logged;
        report.summary.errors[2].rank = Rank::Logged;
        let want = [
            "note: passed, but a framework logged an error (+1 more): problem 1",
            "note: passed, but a line matches error_patterns: problem 0",
        ];
        assert_eq!(report.notes(), want);
        assert_eq!(report.error_count(), 0);
        report.outcome.as_mut().unwrap().exit_code = 1;
        assert_eq!(report.notes().len(), 0);
    }

    #[test]
    fn hidden_lines_are_admitted() {
        let mut report = report(1, 0, false);
        report.summary.excused = 2;
        assert!(report.notes()[0].contains("leave out 2 lines"));
        let layout = report.layout(15);
        assert_eq!(
            (layout.notes, layout.tail_title, layout.tail),
            (1, true, 10)
        );
    }
}
