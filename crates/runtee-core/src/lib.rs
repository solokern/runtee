//! The library behind [`runtee`](https://github.com/solokern/runtee).
//!
//! It runs a command in its own process group, sends all output to a private log file, and
//! condenses that log to the few lines that explain the result. It never prints and never exits:
//! rendering and exit codes belong to the caller.
//!
//! The usual order is [`LogDir::open`], [`LogDir::create_log`], [`run`], [`summarize`], and then a
//! [`Report`] to decide what fits in a given number of lines.
//!
//! ```
//! use runtee_core::{Options, Runner, summarize};
//!
//! let log = "\
//! error[E0308]: mismatched types
//!  --> src/lib.rs:2:22
//! ";
//! let summary = summarize(log.as_bytes(), &Options::default())?;
//! let error = &summary.errors[0];
//! assert_eq!(summary.runner, Runner::Cargo);
//! assert_eq!(error.location.as_ref().unwrap().to_string(), "src/lib.rs:2:22");
//! assert_eq!(error.message, "E0308: mismatched types");
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! `unsafe` code exists only in the private `sys` module. Every other module forbids it.

mod clean;
mod error;
mod exec;
mod guard;
mod location;
mod logdir;
mod patterns;
mod record;
mod report;
mod runner;
mod scan;
#[allow(
    unsafe_code,
    reason = "signals and process groups have no safe API in std"
)]
mod sys;
mod text;

pub use clean::{Cleaned, clean};
pub use error::{Error, Result};
pub use exec::{Outcome, RunSpec, run};
pub use guard::{is_secret_path, open_log, open_regular};
pub use location::Location;
pub use logdir::{LogDir, LogFile, Snapshot};
pub use patterns::{PatternError, Patterns};
pub use record::Record;
pub use report::{Layout, Report};
pub use runner::{Preset, Runner, UnknownPreset};
pub use scan::{Diagnostic, Options, Rank, Summary, Tests, summarize};
pub use text::{clip, clip_message};
