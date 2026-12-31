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
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

/// The exit code for a run that hit its time limit, as in GNU `timeout`.
const TIMED_OUT: i32 = 124;
const NOT_EXECUTABLE: i32 = 126;
const NOT_FOUND: i32 = 127;
/// Whoever cancels a run may be about to kill this process too, so it does not linger.
const CANCEL_GRACE: Duration = Duration::from_secs(3);
/// How long to insist on KILL. The kernel may need a moment to clear away what it has ended.
const KILL_GRACE: Duration = Duration::from_secs(1);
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
    let mut job = match spawn(spec, log) {
        Ok(child) => Job::new(child),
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
    let result = supervise(spec, &mut job, &mut signals, start);
    if result.is_err() {
        // Leave nothing running that nobody is watching.
        let _ = job.end(&mut signals, libc::SIGTERM, CANCEL_GRACE);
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
    job: &mut Job,
    signals: &mut Signals,
    start: Instant,
) -> io::Result<Outcome> {
    loop {
        if let Some(status) = job.try_wait()? {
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
            job.end(signals, libc::SIGTERM, spec.kill_after)?;
            return Ok(Outcome {
                exit_code: TIMED_OUT,
                signal: None,
                timed_out: true,
                duration,
            });
        }
        if let Wake::Cancel(signal) = signals.wait(left)? {
            let duration = start.elapsed();
            job.end(signals, signal, spec.kill_after.min(CANCEL_GRACE))?;
            return Ok(Outcome {
                exit_code: 128 + signal,
                signal: Some(signal),
                timed_out: false,
                duration,
            });
        }
    }
}

/// The command, which leads a process group.
///
/// The group has the process id of its leader. The kernel keeps that id reserved until the leader
/// has been collected *and* the group has no other member. From then on it may name somebody
/// else's group, so nothing may be sent to it.
struct Job {
    leader: Child,
    group: Option<Group>,
    collected: bool,
}

impl Job {
    fn new(leader: Child) -> Self {
        Self {
            group: Group::led_by(&leader),
            leader,
            collected: false,
        }
    }

    /// The exit status of the leader, once there is one. This collects it.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.leader.try_wait()?;
        self.collected |= status.is_some();
        Ok(status)
    }

    /// Signals the whole group while it is certain to be this one.
    ///
    /// After the leader is gone, that takes a look at the group first. A member that ends between
    /// the look and the signal could only do harm if its id went around all others in that instant.
    fn signal(&self, group: Group, signal: i32) {
        if !(self.collected && group.is_gone()) {
            group.signal(signal);
        }
    }

    /// Asks the whole group to end, then kills whatever is left after `grace`.
    fn end(&mut self, signals: &mut Signals, signal: i32, grace: Duration) -> io::Result<()> {
        let Some(group) = self.group else {
            return self.leader.kill();
        };
        self.signal(group, signal);
        // A stopped process only notices the signal once it continues.
        self.signal(group, libc::SIGCONT);
        // Without a grace period, the leader stays uncollected until KILL has been sent.
        if !grace.is_zero() && self.wait_for_group(group, signals, grace)? {
            return Ok(());
        }
        let start = Instant::now();
        loop {
            // Nobody can refuse KILL, but a process that was just being forked may have missed it.
            self.signal(group, libc::SIGKILL);
            if self.wait_for_group(group, signals, GROUP_POLL)? || start.elapsed() > KILL_GRACE {
                return Ok(());
            }
        }
    }

    /// True once the leader has been collected and no other member is left. A second Ctrl-C gives
    /// up early.
    fn wait_for_group(
        &mut self,
        group: Group,
        signals: &mut Signals,
        limit: Duration,
    ) -> io::Result<bool> {
        let start = Instant::now();
        loop {
            // A leader that nobody has collected still counts as a member.
            if self.try_wait()?.is_some() && group.is_gone() {
                return Ok(true);
            }
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero()
                || signals.wait(Some(left.min(GROUP_POLL)))? == Wake::Cancel(libc::SIGINT)
            {
                return Ok(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(script: &str) -> Job {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).stdout(Stdio::piped());
        Job::new(command.process_group(0).spawn().unwrap())
    }

    /// Waits until the script says that it is ready.
    fn read_line(job: &mut Job) -> String {
        let mut line = String::new();
        let output = job.leader.stdout.take().unwrap();
        io::BufRead::read_line(&mut io::BufReader::new(output), &mut line).unwrap();
        line.trim().to_owned()
    }

    #[test]
    fn a_group_outlives_its_leader_until_it_is_ended() {
        for grace in [Duration::ZERO, Duration::from_millis(100)] {
            let mut signals = Signals::install().unwrap();
            // The leader obeys TERM at once, and the other member never does.
            let script = "(trap '' TERM; echo ready; while :; do sleep 1; done) & wait";
            let mut job = start(script);
            assert_eq!(read_line(&mut job), "ready");
            let group = job.group.unwrap();
            let start = Instant::now();
            job.end(&mut signals, libc::SIGTERM, grace).unwrap();
            assert!(group.is_gone(), "{grace:?}");
            assert!(start.elapsed() < Duration::from_secs(1), "{grace:?}");
        }
    }

    #[test]
    fn nothing_is_sent_once_the_group_is_gone() {
        let mut signals = Signals::install().unwrap();
        let mut job = start("exit 3");
        while job.try_wait().unwrap().is_none() {
            signals.wait(Some(GROUP_POLL)).unwrap();
        }
        assert!(job.collected && job.group.unwrap().is_gone());
        // Ending it again must neither fail nor wait.
        let start = Instant::now();
        job.end(&mut signals, libc::SIGTERM, Duration::from_secs(9))
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
