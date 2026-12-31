//! The compact text form.

#![forbid(unsafe_code)]

use crate::{commands::View, config::Config};
use runtee_core::{Cleaned, Diagnostic, Outcome, Report, clip, clip_message};
use std::{fmt::Write, path::Path, time::Duration};

/// Characters per line of quoted log text. The place and the test have limits of their own, so that
/// long names never cost a part of the message.
const WIDTH: usize = 200;
const PLACE_WIDTH: usize = 160;
const TEST_WIDTH: usize = 100;

pub(crate) fn report(view: &View, max_lines: usize) -> String {
    let body = body(view, max_lines);
    let mut out = status(view);
    out.push('\n');
    for line in &body {
        out.push_str(line);
        out.push('\n');
    }
    let total = view.report.summary.lines;
    let _ = writeln!(
        out,
        "log: {} ({}, {})",
        view.log.display(),
        size(view.log_bytes),
        plural(total, "line")
    );
    out
}

/// `FAIL npm test [jest] (exit 1, 2.0s): 3 passed, 3 failed, 1 skipped, 1 warning`
fn status(view: &View) -> String {
    let Report { outcome, summary } = &view.report;
    let ok = view.report.ok();
    let mut out = format!("{} {}", if ok { "PASS" } else { "FAIL" }, view.label);
    let runner = summary.runner;
    if runner != runtee_core::Runner::Generic && !view.label.contains(runner.name()) {
        let _ = write!(out, " [{runner}]");
    }
    let _ = write!(out, " ({})", ending(outcome.as_ref()));
    let mut counts = Vec::new();
    if let Some(tests) = summary.tests {
        counts.extend(tests.passed.map(|n| format!("{} passed", grouped(n))));
        counts.push(format!("{} failed", grouped(tests.failed)));
        if tests.skipped > 0 {
            counts.push(format!("{} skipped", grouped(tests.skipped)));
        }
    } else if !ok && view.report.error_count() > 0 {
        let or_more = if summary.errors_uncounted {
            "or more "
        } else {
            ""
        };
        let word = format!("{or_more}error");
        counts.push(plural(view.report.error_count(), &word));
    }
    if summary.warnings > 0 {
        counts.push(plural(summary.warnings, "warning"));
    }
    if !counts.is_empty() {
        let _ = write!(out, ": {}", counts.join(", "));
    }
    out
}

fn ending(outcome: Option<&Outcome>) -> String {
    let Some(outcome) = outcome else {
        return "exit code unknown".to_owned();
    };
    let time = elapsed(outcome.duration);
    let code = outcome.exit_code;
    match outcome.signal {
        _ if outcome.timed_out => format!("timed out after {time}, exit {code}"),
        Some(signal) => format!("signal {signal}, exit {code}, {time}"),
        None if code == 0 => time,
        None => format!("exit {code}, {time}"),
    }
}

fn body(view: &View, max_lines: usize) -> Vec<String> {
    let report = &view.report;
    let summary = &report.summary;
    let layout = report.layout(max_lines);
    let mut lines = report.notes();
    lines.truncate(layout.notes);
    for (i, error) in summary.errors.iter().take(layout.errors).enumerate() {
        lines.push(error_line(error, &view.base));
        if i < layout.detailed && !error.detail.is_empty() {
            let detail = clip_message(&error.detail.join(" | "), WIDTH);
            lines.push(format!("    {detail}"));
        }
    }
    if layout.mentions_hidden {
        let or = if summary.errors_uncounted { "or " } else { "" };
        let hidden = plural(layout.hidden_errors, &format!("{or}more error"));
        lines.push(format!("+{hidden} in the log"));
    }
    if report.ok() {
        // Something to go by if the log has no test totals.
        let said = summary.pass_line.as_ref().filter(|_| layout.pass_line);
        let last = summary.tail.last().filter(|_| layout.tail > 0);
        let line = said.or(last);
        lines.extend(line.map(|line| format!("last: {}", clip(line, WIDTH))));
        return lines;
    }
    if layout.tail_title {
        let timed_out = report.outcome.is_some_and(|o| o.timed_out);
        lines.push(if layout.errors > 0 || timed_out {
            "last output:".to_owned()
        } else {
            "no known error format, last output:".to_owned()
        });
    }
    let start = summary.tail.len() - layout.tail;
    let tail = summary.tail.iter().skip(start);
    lines.extend(tail.map(|line| format!("  {}", clip(line, WIDTH))));
    lines
}

/// `src/lib.rs:7:30: tests::adds: assertion failed (x2)`
fn error_line(error: &Diagnostic, base: &str) -> String {
    let place = error.location.as_ref().map(|l| l.relative_to(base));
    let parts = [
        place.map(|p| clip_start(&p.to_string(), PLACE_WIDTH)),
        error.test.as_ref().map(|t| clip(t, TEST_WIDTH)),
        Some(clip_message(&error.message, WIDTH)),
    ];
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    let mut line = parts.join(": ");
    if error.count > 1 {
        let _ = write!(line, " (x{})", error.count);
    }
    line
}

/// The end of a place has the file name and the line.
fn clip_start(text: &str, max: usize) -> String {
    let text = clip(text, usize::MAX);
    let Some(extra) = text.chars().count().checked_sub(max).filter(|n| *n > 0) else {
        return text;
    };
    std::iter::once('…')
        .chain(text.chars().skip(extra + 1))
        .collect()
}

pub(crate) fn cleaned(done: Cleaned) -> String {
    format!(
        "removed {} ({}), kept {}, in use {}\n",
        plural(done.removed, "log"),
        size(done.freed_bytes),
        done.kept,
        done.in_use
    )
}

pub(crate) fn config(config: &Config, log_dir: &Path) -> String {
    let mut out = String::new();
    let limit = config.timeout.value;
    let limit = limit.map_or("none".to_owned(), |t| format!("{}s", t.as_secs_f64()));
    let grace = format!("{}s", config.kill_after.value.as_secs_f64());
    for (name, value, source) in [
        (
            "max_lines",
            config.max_lines.value.to_string(),
            config.max_lines.source,
        ),
        (
            "preset",
            config.preset.value.to_string(),
            config.preset.source,
        ),
        ("timeout", limit, config.timeout.source),
        ("kill_after", grace, config.kill_after.source),
        (
            "log_dir",
            log_dir.display().to_string(),
            config.log_dir.source,
        ),
    ] {
        let _ = writeln!(out, "{name:<11}{value}  ({source})");
    }
    for (name, patterns) in [
        ("error", &config.error_patterns),
        ("pass", &config.pass_patterns),
    ] {
        for pattern in patterns {
            let _ = writeln!(out, "{name:<11}{pattern:?}");
        }
    }
    for (name, file) in [
        ("user file", &config.user_file),
        ("repo file", &config.repo_file),
    ] {
        let file = file
            .as_ref()
            .map_or("none".into(), |f| f.display().to_string());
        let _ = writeln!(out, "{name:<11}{file}");
    }
    out
}

fn elapsed(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds < 60 {
        return format!("{:.1}s", time.as_secs_f64());
    }
    format!("{}m{:02}s", seconds / 60, seconds % 60)
}

fn plural(count: u64, word: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{} {word}{s}", grouped(count))
}

/// 1842 becomes 1,842.
fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "GB"), (1 << 20, "MB"), (1 << 10, "KB")];
    let Some((unit, name)) = UNITS.into_iter().find(|(unit, _)| bytes >= *unit) else {
        return format!("{bytes} B");
    };
    // One decimal, rounded, without going through a float.
    let tenths = (u128::from(bytes) * 10 + u128::from(unit / 2)) / u128::from(unit);
    format!("{}.{} {name}", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(grouped(842), "842");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(136_030), "132.8 KB");
        assert_eq!(size(u64::MAX), "17179869184.0 GB");
        assert_eq!(size(1_572_864), "1.5 MB");
        assert_eq!(size(104_857_600), "100.0 MB");
        assert_eq!(elapsed(Duration::from_millis(1240)), "1.2s");
        assert_eq!(elapsed(Duration::from_secs(192)), "3m12s");
    }

    #[test]
    fn a_long_place_keeps_its_end() {
        assert_eq!(clip_start("a/b.rs:1", 8), "a/b.rs:1");
        assert_eq!(clip_start("aé/b.rs:1", 8), "…/b.rs:1");
    }
}
