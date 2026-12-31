//! The command line.

#![forbid(unsafe_code)]

use crate::exit::{Failure, Result};
use runtee_core::Preset;
use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    time::Duration,
};

/// Below three lines there is no room for a single error.
pub(crate) const MIN_LINES: usize = 3;
pub(crate) const MAX_LINES: usize = 200;
const DEFAULT_CLEAN_HOURS: u64 = 24;

/// What to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Run(Run),
    Inspect(Inspect),
    Clean(Clean),
    Config { json: bool },
    Schema,
    AgentGuide,
    Help,
    Version,
}

/// `runtee [options] -- <cmd> [args...]`
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) options: Options,
    pub(crate) program: OsString,
    pub(crate) args: Vec<OsString>,
}

/// `runtee inspect [options] [--] <log-path>`
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Inspect {
    pub(crate) options: Options,
    pub(crate) log: PathBuf,
}

/// `runtee clean [options]`
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Clean {
    pub(crate) options: Options,
    pub(crate) older_than: Duration,
}

/// Flags that were given. `None` leaves the decision to the configuration files.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) json: bool,
    pub(crate) max_lines: Option<usize>,
    pub(crate) preset: Option<Preset>,
    /// `Some(ZERO)` turns off a limit from a configuration file.
    pub(crate) timeout: Option<Duration>,
    pub(crate) kill_after: Option<Duration>,
    pub(crate) log_dir: Option<PathBuf>,
    pub(crate) label: Option<String>,
}

/// Whether errors should be JSON too, decided before the rest is understood.
pub(crate) fn wants_json(args: &[OsString]) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--json")
}

pub(crate) fn parse(args: Vec<OsString>) -> Result<Command> {
    let mut args = Args::new(args);
    match args.peek() {
        Some("inspect") => inspect(args.after_first()),
        Some("clean") => clean(args.after_first()),
        Some("config") => config(args.after_first()),
        Some("agent-guide") => args.after_first().only(Command::AgentGuide),
        Some("--schema") => args.after_first().only(Command::Schema),
        Some("help") => args.after_first().only(Command::Help),
        None => Ok(Command::Help),
        Some(_) => run(args),
    }
}

const RUN_FLAGS: &[&str] = &[
    "--json",
    "--max-lines",
    "--timeout",
    "--kill-after",
    "--preset",
    "--log-dir",
    "--label",
];

fn run(mut args: Args) -> Result<Command> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            Some("--") => {
                let program = args.next().filter(|p| !p.is_empty());
                let program = program.ok_or_else(|| Failure::usage("no command after --"))?;
                return Ok(Command::Run(Run {
                    options,
                    program,
                    args: args.rest(),
                }));
            }
            _ if options.accept(&arg, &mut args, RUN_FLAGS)? => {}
            _ => {
                let arg = arg.display();
                let hint =
                    format!("unexpected {arg:?}. Put -- before the command: runtee -- cargo test");
                return Err(Failure::usage(hint));
            }
        }
    }
    Err(Failure::usage(
        "no command. Use: runtee [options] -- <cmd> [args...]",
    ))
}

fn inspect(mut args: Args) -> Result<Command> {
    let mut options = Options::default();
    let mut log = None;
    let mut only_paths = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") if !only_paths => return Ok(Command::Help),
            Some("-V" | "--version") if !only_paths => return Ok(Command::Version),
            Some("--") if !only_paths => only_paths = true,
            Some("-") if !only_paths => {
                return Err(Failure::usage(
                    "inspect reads a log file, not stdin. Give it a path, or run the command itself: runtee -- <cmd>",
                ));
            }
            Some(flag) if !only_paths && flag.starts_with('-') => {
                let known = &["--json", "--max-lines", "--preset"];
                if !options.accept(&arg, &mut args, known)? {
                    return Err(Failure::usage(format!(
                        "unknown option {flag}. Put -- before a file name that starts with a dash"
                    )));
                }
            }
            _ if log.is_none() => log = Some(PathBuf::from(arg)),
            _ => return Err(Failure::usage("inspect takes one log")),
        }
    }
    let log = log.ok_or_else(|| Failure::usage("no log. Use: runtee inspect <log-path>"))?;
    Ok(Command::Inspect(Inspect { options, log }))
}

fn clean(mut args: Args) -> Result<Command> {
    let mut options = Options::default();
    let mut hours = DEFAULT_CLEAN_HOURS;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            _ if options.accept(&arg, &mut args, &["--json", "--log-dir"])? => {}
            _ => match args.value(&arg, "--older-than-hours")? {
                Some(value) => hours = number(&value, "--older-than-hours")?,
                None => return Err(unknown(&arg)),
            },
        }
    }
    let older_than = Duration::from_secs(hours.saturating_mul(3600));
    Ok(Command::Clean(Clean {
        options,
        older_than,
    }))
}

fn config(args: Args) -> Result<Command> {
    let mut json = false;
    for arg in args.rest() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            Some("--json") => json = true,
            Some("--show") => {}
            _ => return Err(unknown(&arg)),
        }
    }
    Ok(Command::Config { json })
}

impl Options {
    /// Takes `arg` and its value if it is one of the `known` flags.
    fn accept(&mut self, arg: &OsStr, args: &mut Args, known: &[&str]) -> Result<bool> {
        for flag in known {
            if *flag == "--json" {
                if arg == "--json" {
                    self.json = true;
                    return Ok(true);
                }
                continue;
            }
            if let Some(value) = args.value(arg, flag)? {
                self.set(flag, value)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn set(&mut self, flag: &str, value: OsString) -> Result<()> {
        match flag {
            "--max-lines" => self.max_lines = Some(lines(number(&value, flag)?, flag)?),
            "--timeout" => self.timeout = Some(seconds(&value, flag)?),
            "--kill-after" => self.kill_after = Some(seconds(&value, flag)?),
            "--preset" => {
                let preset = utf8(&value, flag)?.parse();
                self.preset = Some(preset.map_err(|e| Failure::usage(format!("{flag}: {e}")))?);
            }
            "--log-dir" => self.log_dir = Some(value.into()),
            "--label" => self.label = Some(utf8(&value, flag)?.to_owned()),
            _ => return Err(unknown(flag.as_ref())),
        }
        Ok(())
    }
}

fn unknown(arg: &OsStr) -> Failure {
    Failure::usage(format!("unexpected {:?}. See runtee --help", arg.display()))
}

fn utf8<'a>(value: &'a OsStr, flag: &str) -> Result<&'a str> {
    let text = value.to_str();
    text.ok_or_else(|| Failure::usage(format!("{flag}: the value is not valid UTF-8")))
}

fn number(value: &OsStr, flag: &str) -> Result<u64> {
    let parsed = utf8(value, flag)?.parse();
    parsed.map_err(|_| Failure::usage(format!("{flag} takes a whole number")))
}

fn seconds(value: &OsStr, flag: &str) -> Result<Duration> {
    let parsed = utf8(value, flag)?.parse().ok().and_then(duration);
    parsed.ok_or_else(|| Failure::usage(format!("{flag} takes a number of seconds")))
}

/// Seconds, with a fraction if need be.
pub(crate) fn duration(seconds: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(seconds).ok()
}

/// Checks a line limit, whichever place it comes from.
pub(crate) fn lines(count: u64, name: &str) -> Result<usize> {
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    if (MIN_LINES..=MAX_LINES).contains(&count) {
        return Ok(count);
    }
    let range = format!("{name} must be between {MIN_LINES} and {MAX_LINES}");
    Err(Failure::usage(range))
}

struct Args(std::iter::Peekable<std::vec::IntoIter<OsString>>);

impl Args {
    fn new(args: Vec<OsString>) -> Self {
        Self(args.into_iter().peekable())
    }

    fn peek(&mut self) -> Option<&str> {
        // An argument that is not UTF-8 is still an argument.
        self.0.peek().map(|a| a.to_str().unwrap_or("?"))
    }

    fn next(&mut self) -> Option<OsString> {
        self.0.next()
    }

    fn after_first(mut self) -> Self {
        self.0.next();
        self
    }

    fn rest(self) -> Vec<OsString> {
        self.0.collect()
    }

    /// For a command that takes nothing but the flags that every command has.
    fn only(mut self, command: Command) -> Result<Command> {
        let Some(extra) = self.next() else {
            return Ok(command);
        };
        match extra.to_str() {
            Some("-h" | "--help") => Ok(Command::Help),
            Some("-V" | "--version") => Ok(Command::Version),
            _ => Err(unknown(&extra)),
        }
    }

    /// The value of `--flag value` or `--flag=value`, if `arg` is that flag.
    fn value(&mut self, arg: &OsStr, flag: &str) -> Result<Option<OsString>> {
        use std::os::unix::ffi::OsStrExt;
        let Some(rest) = arg.as_bytes().strip_prefix(flag.as_bytes()) else {
            return Ok(None);
        };
        match rest {
            [] => match self.0.next_if(|next| next != "--") {
                Some(value) => Ok(Some(value)),
                None => Err(Failure::usage(format!("{flag} needs a value"))),
            },
            [b'=', value @ ..] => Ok(Some(OsStr::from_bytes(value).to_owned())),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::Kind;
    use runtee_core::Runner;

    fn read(line: &str) -> Result<Command> {
        parse(line.split_whitespace().map(OsString::from).collect())
    }

    fn message(line: &str) -> String {
        let failure = read(line).unwrap_err();
        assert_eq!(failure.kind, Kind::Usage, "{line}");
        failure.message
    }

    #[test]
    fn everything_after_the_dashes_belongs_to_the_command() {
        let Command::Run(run) = read("--json --timeout=1.5 -- cargo test --json -- -V").unwrap()
        else {
            panic!("not a run");
        };
        assert!(run.options.json);
        assert_eq!(run.options.timeout, Some(Duration::from_millis(1500)));
        assert_eq!(run.program, "cargo");
        assert_eq!(run.args, ["test", "--json", "--", "-V"]);
    }

    #[test]
    fn both_ways_to_give_a_value() {
        for line in [
            "--preset go --max-lines 9 -- x",
            "--preset=go --max-lines=9 -- x",
        ] {
            let Command::Run(Run { options, .. }) = read(line).unwrap() else {
                panic!("not a run");
            };
            assert_eq!(options.preset, Some(Preset::Only(Runner::Go)));
            assert_eq!(options.max_lines, Some(9));
        }
    }

    #[test]
    fn mistakes_say_what_to_do() {
        for (line, want) in [
            ("cargo test", "Put -- before the command"),
            ("--json", "no command"),
            ("--", "no command after --"),
            ("--timeout -- x", "needs a value"),
            ("--timeout -1 -- x", "number of seconds"),
            ("--timeout nan -- x", "number of seconds"),
            ("--max-lines 2 -- x", "between 3 and 200"),
            ("--preset ruby -- x", "one of auto, cargo"),
            ("--timeouts 1 -- x", "unexpected"),
            ("inspect", "no log"),
            ("inspect a b", "one log"),
            ("inspect --timeout 1 a", "unknown option --timeout"),
            ("clean --older-than-hours x", "whole number"),
            ("clean now", "unexpected"),
            ("config --all", "unexpected"),
            ("--schema x", "unexpected"),
            ("agent-guide x", "unexpected"),
            ("help clean", "unexpected"),
            ("inspect -", "not stdin"),
        ] {
            let got = message(line);
            assert!(got.contains(want), "{line}: {got}");
        }
    }

    #[test]
    fn inspect_can_open_a_file_named_like_a_flag() {
        let Command::Inspect(inspect) = read("inspect --json -- -h").unwrap() else {
            panic!("not an inspect");
        };
        assert_eq!(inspect.log, PathBuf::from("-h"));
        assert_eq!(read("inspect -h").unwrap(), Command::Help);
        assert_eq!(read("inspect -V").unwrap(), Command::Version);
    }

    #[test]
    fn every_command_has_help_and_a_version() {
        for command in [
            "inspect",
            "clean",
            "config",
            "agent-guide",
            "help",
            "--schema",
        ] {
            for flag in ["-h", "--help"] {
                let line = format!("{command} {flag}");
                assert_eq!(read(&line), Ok(Command::Help), "{line}");
            }
            for flag in ["-V", "--version"] {
                let line = format!("{command} {flag}");
                assert_eq!(read(&line), Ok(Command::Version), "{line}");
            }
        }
        assert_eq!(read("help"), Ok(Command::Help));
        assert_eq!(read(""), Ok(Command::Help));
        assert!(matches!(read("inspect -- -"), Ok(Command::Inspect(_))));
    }

    #[test]
    fn json_is_known_even_when_the_rest_is_wrong() {
        let args = |line: &str| -> Vec<_> { line.split(' ').map(OsString::from).collect() };
        assert!(wants_json(&args("--nope --json")));
        assert!(!wants_json(&args("-- cargo --json")));
    }
}
