//! The tools whose output is understood, and how to guess one from a command line.

#![forbid(unsafe_code)]

use std::{ffi::OsStr, fmt, path::Path, str::FromStr};

/// A build or test tool with its own log format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Runner {
    /// Cargo, rustc, Clippy, the Rust test harness and nextest.
    Cargo,
    /// pytest.
    Pytest,
    /// Jest.
    Jest,
    /// Vitest.
    Vitest,
    /// `go build`, `go vet` and `go test`.
    Go,
    /// `SwiftPM`, xcodebuild, XCTest and Swift Testing.
    Swift,
    /// The TypeScript compiler.
    Tsc,
    /// ESLint.
    Eslint,
    /// Anything else: compilers, tracebacks, crashes and lines that look like an error.
    #[default]
    Generic,
}

impl Runner {
    /// Every runner, in the order in which they are asked about a line.
    pub const ALL: [Self; 9] = [
        Self::Cargo,
        Self::Go,
        Self::Pytest,
        Self::Jest,
        Self::Vitest,
        Self::Swift,
        Self::Tsc,
        Self::Eslint,
        Self::Generic,
    ];

    /// The name used on the command line and in JSON.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Pytest => "pytest",
            Self::Jest => "jest",
            Self::Vitest => "vitest",
            Self::Go => "go",
            Self::Swift => "swift",
            Self::Tsc => "tsc",
            Self::Eslint => "eslint",
            Self::Generic => "generic",
        }
    }

    /// Guesses the runner from a command line, looking through wrappers such as `npx`.
    ///
    /// ```
    /// use runtee_core::Runner;
    ///
    /// assert_eq!(Runner::guess(["npx", "vitest", "run"]), Some(Runner::Vitest));
    /// assert_eq!(Runner::guess(["git", "log", "cargo"]), None);
    /// ```
    #[must_use]
    pub fn guess<S: AsRef<OsStr>>(args: impl IntoIterator<Item = S>) -> Option<Self> {
        for (i, arg) in args.into_iter().enumerate() {
            let name = Path::new(arg.as_ref()).file_name().and_then(OsStr::to_str);
            let name = name.unwrap_or_default();
            let name = name.strip_suffix(".js").unwrap_or(name);
            if let Some(found) = Self::by_program(name) {
                return Some(found);
            }
            if i == 0 && !WRAPPERS.contains(&name) {
                return None;
            }
        }
        None
    }

    fn by_program(name: &str) -> Option<Self> {
        Some(match name {
            "cargo" | "rustc" | "cross" | "cargo-nextest" => Self::Cargo,
            "pytest" | "py.test" => Self::Pytest,
            "jest" => Self::Jest,
            "vitest" => Self::Vitest,
            "go" | "gotestsum" => Self::Go,
            "swift" | "swiftc" | "xcodebuild" => Self::Swift,
            "tsc" | "vue-tsc" | "tsgo" => Self::Tsc,
            "eslint" => Self::Eslint,
            _ => return None,
        })
    }
}

/// Programs whose arguments name the real command.
const WRAPPERS: [&str; 27] = [
    "arch",
    "bun",
    "bunx",
    "bundle",
    "caffeinate",
    "corepack",
    "deno",
    "direnv",
    "env",
    "hatch",
    "make",
    "mise",
    "nice",
    "nix",
    "node",
    "npm",
    "npx",
    "pipenv",
    "pnpm",
    "poetry",
    "python",
    "python3",
    "time",
    "uv",
    "uvx",
    "xcrun",
    "yarn",
];

impl fmt::Display for Runner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Which log formats to look for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Preset {
    /// All of them. One command may well run several tools.
    #[default]
    Auto,
    /// One runner, with the generic rules as a fallback.
    Only(Runner),
}

impl Preset {
    /// The name used on the command line, in configuration files and in JSON.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Only(runner) => runner.name(),
        }
    }
}

impl fmt::Display for Preset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The name does not belong to any preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownPreset;

impl fmt::Display for UnknownPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a preset is one of auto")?;
        Runner::ALL.iter().try_for_each(|r| write!(f, ", {r}"))
    }
}

impl std::error::Error for UnknownPreset {}

impl FromStr for Preset {
    type Err = UnknownPreset;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == Self::Auto.name() {
            return Ok(Self::Auto);
        }
        let mut all = Runner::ALL.into_iter();
        let found = all.find(|r| r.name() == text);
        found.map(Self::Only).ok_or(UnknownPreset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses() {
        let guess = |line: &str| Runner::guess(line.split(' '));
        for (line, want) in [
            ("/opt/bin/cargo test", Some(Runner::Cargo)),
            ("python3 -m pytest -q", Some(Runner::Pytest)),
            ("node node_modules/jest/bin/jest.js", Some(Runner::Jest)),
            ("env CI=1 go test ./...", Some(Runner::Go)),
            ("xcrun xcodebuild test", Some(Runner::Swift)),
            ("npx tsc --noEmit", Some(Runner::Tsc)),
            ("npm test", None),
            ("git log cargo", None),
            ("", None),
        ] {
            assert_eq!(guess(line), want, "{line}");
        }
    }

    #[test]
    fn preset_names_round_trip() {
        assert_eq!("auto".parse(), Ok(Preset::Auto));
        for runner in Runner::ALL {
            assert_eq!(runner.name().parse(), Ok(Preset::Only(runner)));
        }
        assert_eq!("Cargo".parse::<Preset>(), Err(UnknownPreset));
        assert!(UnknownPreset.to_string().contains("auto, cargo, go"));
    }
}
