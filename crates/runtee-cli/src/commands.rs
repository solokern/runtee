//! What each subcommand does.

#![forbid(unsafe_code)]

use crate::{
    args::{Clean, Inspect, Options, Run},
    config::{Config, Source},
    exit::Result,
    json, output, text,
};
use runtee_core::{
    LogDir, LogFile, Preset, Record, Report, RunSpec, Runner, Snapshot, clip, open_log, summarize,
};
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::ExitCode,
};

const MAX_LABEL: usize = 60;

/// A report with all that is needed to print it.
pub(crate) struct View {
    pub(crate) kind: &'static str,
    pub(crate) label: String,
    pub(crate) log: PathBuf,
    pub(crate) log_bytes: u64,
    pub(crate) report: Report,
    /// Paths below this folder are shown relative to it.
    pub(crate) base: String,
}

pub(crate) fn run(run: Run) -> Result<ExitCode> {
    let config = Config::load(&run.options)?;
    let hint = Runner::guess(std::iter::once(&run.program).chain(&run.args));
    let label = run.options.label.as_deref().map(|l| clip(l, MAX_LABEL));
    let label = label
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| label_for(&run.program, &run.args));
    let mut log = log_dir(&config)?.create_log()?;
    let spec = RunSpec {
        program: run.program,
        args: run.args,
        timeout: config.timeout.value,
        kill_after: config.kill_after.value,
    };
    let outcome = runtee_core::run(&spec, &mut log)?;
    // From here on the command has run, so its exit code is what counts. Trouble with the summary
    // is worth a warning, never a different code.
    let code = ExitCode::from(u8::try_from(outcome.exit_code).unwrap_or(u8::MAX));
    let record = Record {
        outcome,
        label,
        hint,
    };
    if log.is_in_place() {
        if let Err(e) = record.save(log.path()) {
            output::warn(&e.to_string());
        }
    } else {
        output::warn("the command removed or replaced its log, so the path below is no longer it");
    }
    match read_run(&config, &log, record) {
        Ok(view) => show(&view, &config, run.options.json),
        Err(e) => output::warn(&format!("cannot read the log back: {e}")),
    }
    Ok(code)
}

fn read_run(config: &Config, log: &LogFile, record: Record) -> io::Result<View> {
    let snapshot = log.snapshot()?;
    view("run", config, snapshot, log.path(), Some(record))
}

pub(crate) fn inspect(inspect: &Inspect) -> Result<ExitCode> {
    let config = Config::load(&inspect.options)?;
    let file = open_log(&inspect.log)?;
    let shown = inspect.log.display();
    let context = |source| runtee_core::Error::Io {
        context: format!("read {shown}"),
        source,
    };
    let path = std::path::absolute(&inspect.log).map_err(context)?;
    let record = Record::load(&path);
    let snapshot = Snapshot::new(&file).map_err(context)?;
    let view = view("inspect", &config, snapshot, &path, record).map_err(context)?;
    show(&view, &config, inspect.options.json);
    Ok(ExitCode::SUCCESS)
}

fn view(
    kind: &'static str,
    config: &Config,
    log: Snapshot<'_>,
    path: &Path,
    record: Option<Record>,
) -> io::Result<View> {
    let log_bytes = log.size();
    let hint = record.as_ref().and_then(|r| r.hint);
    let (preset, hint) = match (config.preset.value, config.preset.source) {
        // The wrong preset would hide failures, so one from a repository is only a hint.
        (Preset::Only(runner), Source::Repo) => (Preset::Auto, Some(runner)),
        (preset, _) => (preset, hint),
    };
    let options = runtee_core::Options {
        preset,
        hint,
        patterns: config.patterns.clone(),
    };
    let summary = summarize(log, &options)?;
    let outcome = record.as_ref().map(|r| r.outcome);
    let label = record.map_or_else(
        || path.file_name().unwrap_or_default().display().to_string(),
        |r| r.label,
    );
    Ok(View {
        kind,
        label: clip(&label, MAX_LABEL),
        log: path.to_owned(),
        log_bytes,
        report: Report { outcome, summary },
        base: env::current_dir().map_or(String::new(), |p| p.display().to_string()),
    })
}

fn show(view: &View, config: &Config, as_json: bool) {
    let max_lines = config.max_lines.value;
    output::print(&if as_json {
        json::report(view, max_lines)
    } else {
        text::report(view, max_lines)
    });
}

pub(crate) fn clean(clean: &Clean) -> Result<ExitCode> {
    let config = Config::load(&clean.options)?;
    let done = runtee_core::clean(&log_dir(&config)?, clean.older_than)?;
    output::print(&if clean.options.json {
        json::cleaned(done)
    } else {
        text::cleaned(done)
    });
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn config(as_json: bool) -> Result<ExitCode> {
    let config = Config::load(&Options::default())?;
    let folder = match &config.log_dir.value {
        Some(folder) => folder.clone(),
        None => LogDir::default_path()?,
    };
    output::print(&if as_json {
        json::config(&config, &folder)
    } else {
        text::config(&config, &folder)
    });
    Ok(ExitCode::SUCCESS)
}

fn log_dir(config: &Config) -> runtee_core::Result<LogDir> {
    match &config.log_dir.value {
        Some(folder) => LogDir::open(folder),
        None => LogDir::open_default(),
    }
}

/// `cargo test`, `npm run`, `sh`. Further arguments may be long, or secret.
fn label_for(program: &OsString, args: &[OsString]) -> String {
    let name = Path::new(program).file_name().unwrap_or(program);
    let name = name.display().to_string();
    let is_word = |a: &&str| {
        let mut chars = a.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && a.len() <= 24
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':'))
    };
    match args.first().and_then(|a| a.to_str()).filter(is_word) {
        Some(verb) => clip(&format!("{name} {verb}"), MAX_LABEL),
        None => clip(&name, MAX_LABEL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        let label = |line: &str| {
            let mut words = line.split(' ').map(OsString::from);
            let program = words.next().unwrap();
            label_for(&program, &words.collect::<Vec<_>>())
        };
        for (line, want) in [
            ("/usr/bin/cargo test --lib", "cargo test"),
            ("npm run test:unit", "npm run"),
            ("sh -c secret", "sh"),
            ("cat notes/a.txt", "cat"),
            ("deploy sk-0123456789012345678901234567", "deploy"),
        ] {
            assert_eq!(label(line), want);
        }
    }
}
