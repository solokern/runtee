//! Layered settings: defaults, the user's file, the repository's file, then flags.
//!
//! The repository's file arrives with a `git clone`, so it is not trusted. It may tune what the
//! summary looks like and nothing else. See [`REPO_KEYS`].

#![forbid(unsafe_code)]

use crate::{
    args::{Options, duration, lines},
    exit::{Failure, Result},
};
use runtee_core::{Patterns, Preset, open_regular};
use serde::Deserialize;
use std::{
    env, fmt,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

const REPO_FILE: &str = ".runtee.toml";
/// All that a repository may set.
const REPO_KEYS: &str = "max_lines, preset, error_patterns and pass_patterns";
const MAX_BYTES: u64 = 64 * 1024;
/// How many patterns of each kind a repository may add. Your own file can have more.
const REPO_PATTERNS: usize = 8;

const DEFAULT_MAX_LINES: usize = 15;
const DEFAULT_KILL_AFTER: Duration = Duration::from_secs(5);

/// Where a value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Default,
    User,
    Repo,
    Flag,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Default => "default",
            Self::User => "user",
            Self::Repo => "repo",
            Self::Flag => "flag",
        })
    }
}

/// A value that remembers which layer set it.
#[derive(Clone, Debug)]
pub(crate) struct Setting<T> {
    pub(crate) value: T,
    pub(crate) source: Source,
}

impl<T> Setting<T> {
    const fn new(value: T) -> Self {
        Self {
            value,
            source: Source::Default,
        }
    }

    fn set(&mut self, value: Option<T>, source: Source) {
        if let Some(value) = value {
            *self = Self { value, source };
        }
    }
}

/// The settings in effect.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    pub(crate) max_lines: Setting<usize>,
    pub(crate) preset: Setting<Preset>,
    pub(crate) timeout: Setting<Option<Duration>>,
    pub(crate) kill_after: Setting<Duration>,
    /// `None` stands for the default folder.
    pub(crate) log_dir: Setting<Option<PathBuf>>,
    /// Both files add to these lists. Neither can remove from them.
    pub(crate) error_patterns: Vec<String>,
    pub(crate) pass_patterns: Vec<String>,
    /// Both lists, compiled.
    pub(crate) patterns: Patterns,
    /// The files that were read.
    pub(crate) user_file: Option<PathBuf>,
    pub(crate) repo_file: Option<PathBuf>,
}

/// One configuration file. A misspelled key is an error, not a silent default.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer {
    max_lines: Option<u64>,
    preset: Option<String>,
    timeout: Option<f64>,
    kill_after: Option<f64>,
    log_dir: Option<PathBuf>,
    #[serde(default)]
    error_patterns: Vec<String>,
    #[serde(default)]
    pass_patterns: Vec<String>,
}

impl Config {
    fn defaults() -> Self {
        Self {
            max_lines: Setting::new(DEFAULT_MAX_LINES),
            preset: Setting::new(Preset::Auto),
            timeout: Setting::new(None),
            kill_after: Setting::new(DEFAULT_KILL_AFTER),
            log_dir: Setting::new(None),
            error_patterns: Vec::new(),
            pass_patterns: Vec::new(),
            patterns: Patterns::default(),
            user_file: None,
            repo_file: None,
        }
    }

    /// Reads all layers for the current folder.
    pub(crate) fn load(options: &Options) -> Result<Self> {
        let folder = env::current_dir()
            .map_err(|e| Failure::refused(format!("cannot tell the current folder: {e}")))?;
        let mut config = Self::defaults();
        if let Some(path) = user_file()
            && let Some(text) = read_user(&path)?
        {
            config.apply(parse(&text, &path)?, Source::User, &path)?;
            config.user_file = Some(path);
        }
        if let Some(path) = find_repo_file(&folder) {
            let layer = parse(&read_repo(&path)?, &path)?;
            check_floor(&layer, &path)?;
            config.apply(layer, Source::Repo, &path)?;
            config.repo_file = Some(path);
        }
        config.apply_flags(options);
        Ok(config)
    }

    fn apply(&mut self, layer: Layer, source: Source, path: &Path) -> Result<()> {
        let wrong = |what: String| Failure::refused(format!("{}: {what}", path.display()));
        let limit = layer.max_lines.map(|n| lines(n, "max_lines")).transpose();
        self.max_lines
            .set(limit.map_err(|e| wrong(e.message))?, source);
        let preset = layer.preset.map(|name| name.parse()).transpose();
        let preset = preset.map_err(|e| wrong(format!("preset: {e}")))?;
        self.preset.set(preset, source);
        let time = |seconds: Option<f64>, name: &str| {
            let time = seconds.map(|s| duration(s).ok_or(s)).transpose();
            time.map_err(|s| wrong(format!("{name}: {s} is not a number of seconds")))
        };
        let timeout = time(layer.timeout, "timeout")?;
        self.timeout.set(timeout.map(limited), source);
        self.kill_after
            .set(time(layer.kill_after, "kill_after")?, source);
        if layer.log_dir.as_ref().is_some_and(|d| !d.is_absolute()) {
            return Err(wrong("log_dir must be an absolute path".to_owned()));
        }
        self.log_dir.set(layer.log_dir.map(Some), source);
        let patterns = Patterns::new(&layer.error_patterns, &layer.pass_patterns);
        self.patterns
            .add(patterns.map_err(|e| wrong(e.to_string()))?);
        self.error_patterns.extend(layer.error_patterns);
        self.pass_patterns.extend(layer.pass_patterns);
        Ok(())
    }

    fn apply_flags(&mut self, options: &Options) {
        self.max_lines.set(options.max_lines, Source::Flag);
        self.preset.set(options.preset, Source::Flag);
        self.timeout.set(options.timeout.map(limited), Source::Flag);
        self.kill_after.set(options.kill_after, Source::Flag);
        self.log_dir
            .set(options.log_dir.clone().map(Some), Source::Flag);
    }
}

/// Zero stands for "no limit", as in GNU `timeout`.
fn limited(limit: Duration) -> Option<Duration> {
    (!limit.is_zero()).then_some(limit)
}

/// The security floor: what a repository may never decide, whatever else changes here.
fn check_floor(layer: &Layer, path: &Path) -> Result<()> {
    let off_limits = [
        ("timeout", layer.timeout.is_some()),
        ("kill_after", layer.kill_after.is_some()),
        ("log_dir", layer.log_dir.is_some()),
    ];
    let path = path.display();
    for (key, patterns) in [
        ("error_patterns", &layer.error_patterns),
        ("pass_patterns", &layer.pass_patterns),
    ] {
        if patterns.len() > REPO_PATTERNS {
            return Err(Failure::refused(format!(
                "{path} has {} {key}. A repository can add {REPO_PATTERNS}",
                patterns.len()
            )));
        }
    }
    let Some((key, _)) = off_limits.into_iter().find(|(_, is_set)| *is_set) else {
        return Ok(());
    };
    Err(Failure::refused(format!(
        "{path} sets {key}, which only your own configuration or a flag may do. A repository can set {REPO_KEYS}"
    )))
}

fn parse(text: &str, path: &Path) -> Result<Layer> {
    toml::from_str(text).map_err(|e| Failure::refused(format!("{}: {e}", path.display())))
}

/// `$XDG_CONFIG_HOME/runtee/config.toml` or `~/.config/runtee/config.toml`, on macOS as well.
fn user_file() -> Option<PathBuf> {
    let folder = |name| {
        let path = env::var_os(name).map(PathBuf::from);
        path.filter(|p| p.is_absolute())
    };
    let config = folder("XDG_CONFIG_HOME").or_else(|| Some(folder("HOME")?.join(".config")))?;
    Some(config.join("runtee/config.toml"))
}

/// The nearest `.runtee.toml`, up to the root of the repository. Outside of a repository only the
/// current folder counts, so nobody can plant a file in `/tmp`.
fn find_repo_file(folder: &Path) -> Option<PathBuf> {
    // A broken link must be refused, not skipped.
    let exists = |path: &Path| path.symlink_metadata().is_ok();
    let mut nearest = None;
    for parent in folder.ancestors() {
        let file = parent.join(REPO_FILE);
        if nearest.is_none() && exists(&file) {
            nearest = Some(file);
        }
        if exists(&parent.join(".git")) {
            return nearest;
        }
    }
    nearest.filter(|file| file.parent() == Some(folder))
}

/// The user may link this file into a dotfiles repository, so links are fine.
fn read_user(path: &Path) -> Result<Option<String>> {
    match File::open(path) {
        Ok(file) => read(file, path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unreadable(path, &e.to_string())),
    }
}

/// A link could make the error message for bad TOML quote some other file.
fn read_repo(path: &Path) -> Result<String> {
    read(open_regular(path)?, path)
}

fn read(file: File, path: &Path) -> Result<String> {
    let mut text = String::new();
    let read = file.take(MAX_BYTES + 1).read_to_string(&mut text);
    match read {
        Err(e) => Err(unreadable(path, &e.to_string())),
        Ok(size) if size as u64 > MAX_BYTES => Err(unreadable(path, "it is larger than 64 KiB")),
        Ok(_) => Ok(text),
    }
}

fn unreadable(path: &Path, why: &str) -> Failure {
    Failure::refused(format!("cannot read {}: {why}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::Kind;
    use runtee_core::Runner;

    fn apply(config: &mut Config, text: &str, source: Source) -> Result<()> {
        let path = Path::new("x.toml");
        let layer = parse(text, path)?;
        if source == Source::Repo {
            check_floor(&layer, path)?;
        }
        config.apply(layer, source, path)
    }

    #[test]
    fn later_layers_win_and_patterns_add_up() {
        let mut config = Config::defaults();
        let user = "max_lines = 30\ntimeout = 600\nkill_after = 0.5\nerror_patterns = ['^U ']";
        apply(&mut config, user, Source::User).unwrap();
        let repo =
            "max_lines = 20\npreset = 'go'\nerror_patterns = ['^R ']\npass_patterns = ['^ok$']";
        apply(&mut config, repo, Source::Repo).unwrap();
        config.apply_flags(&Options {
            max_lines: Some(5),
            timeout: Some(Duration::ZERO),
            ..Options::default()
        });
        assert_eq!(
            (config.max_lines.value, config.max_lines.source),
            (5, Source::Flag)
        );
        assert_eq!(config.preset.value, Preset::Only(Runner::Go));
        assert_eq!(config.preset.source, Source::Repo);
        assert_eq!(
            (config.timeout.value, config.timeout.source),
            (None, Source::Flag)
        );
        assert_eq!(config.kill_after.value, Duration::from_millis(500));
        assert_eq!(config.error_patterns, ["^U ", "^R "]);
        assert_eq!(config.pass_patterns, ["^ok$"]);
    }

    #[test]
    fn a_repository_cannot_go_below_the_floor() {
        for text in [
            "log_dir = '/tmp/public'",
            "timeout = 1",
            "kill_after = 0",
            "command = 'sh -c evil'",
            "process_group = false",
            "secret_denylist = []",
            "[hooks]\nbefore = 'evil'",
            "error_patterns = ['1','2','3','4','5','6','7','8','9']",
            "pass_patterns = ['1','2','3','4','5','6','7','8','9']",
        ] {
            let mut config = Config::defaults();
            let failure = apply(&mut config, text, Source::Repo).unwrap_err();
            assert_eq!(failure.kind, Kind::Refused, "{text}");
        }
    }

    #[test]
    fn bad_values_name_the_file() {
        for text in [
            "max_lines = 2",
            "max_lines = 'x'",
            "preset = 'ruby'",
            "timeout = -1",
            "timeout = nan",
            "log_dir = 'relative'",
            "error_patterns = ['(']",
            "pass_patterns = ['.*']",
        ] {
            let mut config = Config::defaults();
            let failure = apply(&mut config, text, Source::User).unwrap_err();
            assert_eq!(failure.kind, Kind::Refused, "{text}");
            assert!(
                failure.message.starts_with("x.toml: "),
                "{}",
                failure.message
            );
        }
    }
}
