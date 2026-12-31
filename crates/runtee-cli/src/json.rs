//! The JSON form. Its shape is a promise: see `schemas/v1.output.schema.json`.

#![forbid(unsafe_code)]

use crate::{
    commands::View,
    config::{Config, Setting, Source},
    exit::Failure,
};
use runtee_core::{Cleaned, Diagnostic, Tests, clip};
use serde::Serialize;
use std::path::Path;

/// Goes up when a field changes its meaning or goes away. New fields do not count.
const SCHEMA_VERSION: u32 = 1;
const WIDTH: usize = 400;

#[derive(Serialize)]
struct Envelope<T> {
    schema_version: u32,
    kind: &'static str,
    ok: bool,
    #[serde(flatten)]
    body: T,
}

fn render<T: Serialize>(kind: &'static str, ok: bool, body: T) -> String {
    let envelope = Envelope {
        schema_version: SCHEMA_VERSION,
        kind,
        ok,
        body,
    };
    // Serializing plain structs of numbers and strings cannot fail.
    let mut out = serde_json::to_string(&envelope).unwrap_or_default();
    out.push('\n');
    out
}

#[derive(Serialize)]
struct ReportBody<'a> {
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    duration_ms: Option<u64>,
    label: &'a str,
    runner: &'static str,
    tests: Option<TestsBody>,
    warnings: u64,
    errors_total: u64,
    errors: Vec<ErrorBody<'a>>,
    notes: Vec<String>,
    tail: Vec<String>,
    log: LogBody,
}

#[derive(Serialize)]
struct TestsBody {
    passed: Option<u64>,
    failed: u64,
    skipped: u64,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    file: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    test: Option<&'a str>,
    message: &'a str,
    detail: &'a [String],
    count: u64,
}

#[derive(Serialize)]
struct LogBody {
    path: String,
    bytes: u64,
    lines: u64,
}

pub(crate) fn report(view: &View, max_lines: usize) -> String {
    let report = &view.report;
    let summary = &report.summary;
    let layout = report.layout(max_lines);
    let outcome = report.outcome;
    let errors = summary.errors.iter().take(layout.errors).enumerate();
    let tail = summary.pass_line.iter().filter(|_| report.ok());
    let tail = tail.chain(summary.tail.iter().rev().take(layout.tail).rev());
    let body = ReportBody {
        exit_code: outcome.map(|o| o.exit_code),
        signal: outcome.and_then(|o| o.signal),
        timed_out: outcome.is_some_and(|o| o.timed_out),
        duration_ms: outcome.map(|o| u64::try_from(o.duration.as_millis()).unwrap_or(u64::MAX)),
        label: &view.label,
        runner: summary.runner.name(),
        tests: summary.tests.map(tests),
        warnings: summary.warnings,
        errors_total: report.error_count(),
        errors: errors
            .map(|(i, e)| error(e, i < layout.detailed, &view.base))
            .collect(),
        notes: report.notes(),
        tail: tail.map(|line| clip(line, WIDTH)).collect(),
        log: LogBody {
            path: view.log.display().to_string(),
            bytes: view.log_bytes,
            lines: summary.lines,
        },
    };
    render(view.kind, report.ok(), body)
}

fn tests(tests: Tests) -> TestsBody {
    let Tests {
        passed,
        failed,
        skipped,
    } = tests;
    TestsBody {
        passed,
        failed,
        skipped,
    }
}

fn error<'a>(error: &'a Diagnostic, with_detail: bool, base: &str) -> ErrorBody<'a> {
    let place = error.location.as_ref().map(|l| l.relative_to(base));
    ErrorBody {
        line: place.as_ref().and_then(|p| p.line),
        column: place.as_ref().and_then(|p| p.column),
        file: place.map(|p| p.file),
        test: error.test.as_deref(),
        message: &error.message,
        detail: if with_detail { &error.detail } else { &[] },
        count: error.count,
    }
}

pub(crate) fn cleaned(done: Cleaned) -> String {
    #[derive(Serialize)]
    struct Body {
        removed: u64,
        freed_bytes: u64,
        kept: u64,
        in_use: u64,
    }
    let Cleaned {
        removed,
        freed_bytes,
        kept,
        in_use,
    } = done;
    let body = Body {
        removed,
        freed_bytes,
        kept,
        in_use,
    };
    render("clean", true, body)
}

pub(crate) fn failure(failure: &Failure) -> String {
    #[derive(Serialize)]
    struct Body<'a> {
        exit_code: u8,
        error: Reason<'a>,
    }
    #[derive(Serialize)]
    struct Reason<'a> {
        code: &'static str,
        message: &'a str,
    }
    let body = Body {
        exit_code: failure.kind.code(),
        error: Reason {
            code: failure.kind.name(),
            message: &failure.message,
        },
    };
    render("error", false, body)
}

pub(crate) fn config(config: &Config, log_dir: &Path) -> String {
    #[derive(Serialize)]
    struct Body<'a> {
        settings: Settings<'a>,
        error_patterns: &'a [String],
        pass_patterns: &'a [String],
        user_file: Option<String>,
        repo_file: Option<String>,
    }
    #[derive(Serialize)]
    struct Settings<'a> {
        max_lines: Sourced<usize>,
        preset: Sourced<&'a str>,
        timeout: Sourced<Option<f64>>,
        kill_after: Sourced<f64>,
        log_dir: Sourced<String>,
    }
    #[derive(Serialize)]
    struct Sourced<T> {
        value: T,
        source: String,
    }
    fn sourced<T, U>(setting: &Setting<T>, value: U) -> Sourced<U> {
        let source: Source = setting.source;
        Sourced {
            value,
            source: source.to_string(),
        }
    }
    let path = |p: &Path| p.display().to_string();
    let body = Body {
        settings: Settings {
            max_lines: sourced(&config.max_lines, config.max_lines.value),
            preset: sourced(&config.preset, config.preset.value.name()),
            timeout: sourced(
                &config.timeout,
                config.timeout.value.map(|t| t.as_secs_f64()),
            ),
            kill_after: sourced(&config.kill_after, config.kill_after.value.as_secs_f64()),
            log_dir: sourced(&config.log_dir, path(log_dir)),
        },
        error_patterns: &config.error_patterns,
        pass_patterns: &config.pass_patterns,
        user_file: config.user_file.as_deref().map(path),
        repo_file: config.repo_file.as_deref().map(path),
    };
    render("config", true, body)
}
