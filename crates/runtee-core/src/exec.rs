//! Runs one command in its own process group, with both streams going straight to the log.

#![forbid(unsafe_code)]

use crate::{
    Error, LogFile, Result,
    sys::{Group, Signals, Wake},
};
use std::{
    ffi::OsString,
    io::{self, IsTerminal},
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// The exit code for a run that hit its time limit, as in GNU `timeout`.
const TIMED_OUT: i32 = 124;
const NOT_EXECUTABLE: i32 = 126;
const NOT_FOUND: i32 = 127;
/// Whoever cancels a run may be about to kill this process too, so it does not linger.
const CANCEL_GRACE: Duration = Duration::from_secs(3);
/// The kernel reports the exit of a process, not of a group, so an ending group is polled.
const GROUP_POLL: Duration = Duration::from_millis(15);

/// What to run, and for how long.
#[derive(Clone, Debug)]
pub struct RunSpec {
    /// The program, looked up in `PATH`. Never a shell command line.
    pub program: OsString,
    /// Its arguments, passed on untouched.
    pub args: Vec<OsString>,
    /// The time limit. `None` waits forever.
    pub timeout: Option<Duration>,
    /// How long the group may take to end after TERM before it gets KILL.
    pub kill_after: Duration,
}

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The command's own code, 128+N when signal N ended it, 124 after a timeout, and 126 or 127
    /// if it could not be started.
    pub exit_code: i32,
    /// The signal that ended the command, or that cancelled the run.
    pub signal: Option<i32>,
    /// The time limit was reached.
    pub timed_out: bool,
    /// Up to the exit, the timeout or the cancellation, without the time that cleaning up took.
    pub duration: Duration,
}

/// Runs the command and waits for it.
///
/// Signal handlers belong to the whole process, so a second call waits until the first is done.
/// While a call is active, HUP, INT, QUIT and TERM cancel the command instead of this process.
///
/// # Errors
///
/// Only if supervising fails. A command that cannot be started is an [`Outcome`] with code 126 or
/// 127, and the reason goes to the log.
pub fn run(spec: &RunSpec, log: &mut LogFile) -> Result<Outcome> {
    let mut signals = Signals::install().map_err(Error::io("watch for signals"))?;
    let start = Instant::now();
    let mut child = match spawn(spec, log) {
        Ok(child) => child,
        Err(e) => {
            let program = spec.program.display();
            log.append(&format!("runtee: error: cannot run {program}: {e}"))
                .map_err(Error::io("write to the log"))?;
            let exit_code = match e.kind() {
                io::ErrorKind::NotFound => NOT_FOUND,
                _ => NOT_EXECUTABLE,
            };
            return Ok(Outcome {
                exit_code,
                signal: None,
                timed_out: false,
                duration: start.elapsed(),
            });
        }
    };
    let result = supervise(spec, &mut child, &mut signals, start);
    if result.is_err() {
        // Leave nothing running that nobody is watching.
        let _ = end_group(&mut child, &mut signals, libc::SIGTERM, CANCEL_GRACE);
    }
    result.map_err(Error::io("supervise the command"))
}

fn spawn(spec: &RunSpec, log: &LogFile) -> io::Result<Child> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .stdout(log.output()?)
        .stderr(log.output()?)
        .process_group(0);
    // A background group that reads from the terminal is stopped, and would hang.
    if io::stdin().is_terminal() {
        command.stdin(Stdio::null());
    }
    command.spawn()
}

fn supervise(
    spec: &RunSpec,
    child: &mut Child,
    signals: &mut Signals,
    start: Instant,
) -> io::Result<Outcome> {
    loop {
        if let Some(status) = child.try_wait()? {
            let signal = status.signal();
            return Ok(Outcome {
                exit_code: status.code().unwrap_or(128 + signal.unwrap_or(0)),
                signal,
                timed_out: false,
                duration: start.elapsed(),
            });
        }
        let duration = start.elapsed();
        let left = spec.timeout.map(|limit| limit.saturating_sub(duration));
        if left.is_some_and(|left| left.is_zero()) {
            end_group(child, signals, libc::SIGTERM, spec.kill_after)?;
            return Ok(Outcome {
                exit_code: TIMED_OUT,
                signal: None,
                timed_out: true,
                duration,
            });
        }
        if let Wake::Cancel(signal) = signals.wait(left)? {
            let duration = start.elapsed();
            end_group(child, signals, signal, spec.kill_after.min(CANCEL_GRACE))?;
            return Ok(Outcome {
                exit_code: 128 + signal,
                signal: Some(signal),
                timed_out: false,
                duration,
            });
        }
    }
}

/// Asks the whole group to end, then kills whatever is left after `grace`.
fn end_group(
    child: &mut Child,
    signals: &mut Signals,
    signal: i32,
    grace: Duration,
) -> io::Result<()> {
    let Some(group) = Group::led_by(child) else {
        return child.kill();
    };
    group.signal(signal);
    // A stopped process only notices the signal once it continues.
    group.signal(libc::SIGCONT);
    if !wait_for_group(group, child, signals, grace)? {
        group.signal(libc::SIGKILL);
        child.wait()?;
        // KILL cannot be refused, but the kernel may need a moment.
        wait_for_group(group, child, signals, Duration::from_secs(1))?;
    }
    Ok(())
}

/// True once the leader has been reaped and no other member is left. A second Ctrl-C gives up
/// early.
fn wait_for_group(
    group: Group,
    child: &mut Child,
    signals: &mut Signals,
    limit: Duration,
) -> io::Result<bool> {
    let start = Instant::now();
    loop {
        if child.try_wait()?.is_some() && group.is_gone() {
            return Ok(true);
        }
        let left = limit.saturating_sub(start.elapsed());
        if left.is_zero() || signals.wait(Some(left.min(GROUP_POLL)))? == Wake::Cancel(libc::SIGINT)
        {
            return Ok(false);
        }
    }
}
