//! Turns signals into readable bytes, the classic self-pipe.

use libc::c_int;
use std::{
    io::{self, Read},
    mem::MaybeUninit,
    os::{fd::AsRawFd, unix::net::UnixStream},
    ptr,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicI32, Ordering},
    },
    time::Duration,
};

/// What a user or a supervisor sends to stop a job.
const CANCEL: [c_int; 4] = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM];
/// The kernel rejects very long socket timeouts, so a longer wait is several waits.
const LONGEST_WAIT: Duration = Duration::from_secs(3600);

/// Where the handler writes. Negative while no [`Signals`] exists.
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);
/// Signal handlers belong to the whole process, so only one [`Signals`] may exist at a time.
static OWNER: Mutex<()> = Mutex::new(());

/// Why [`Signals::wait`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    /// Some child changed state.
    Child,
    /// This process was asked to stop with this signal.
    Cancel(c_int),
    /// The time is up, or nothing happened. Look again.
    Nothing,
}

/// Catches SIGCHLD and the cancelling signals until it is dropped.
pub(crate) struct Signals {
    reader: UnixStream,
    /// Kept open for the handler, which only knows its number.
    _writer: UnixStream,
    replaced: Vec<(c_int, libc::sigaction)>,
    _owner: MutexGuard<'static, ()>,
}

impl Signals {
    /// Waits for any other owner in this process to finish first.
    pub(crate) fn install() -> io::Result<Self> {
        let owner = OWNER.lock().unwrap_or_else(PoisonError::into_inner);
        let (reader, writer) = UnixStream::pair()?;
        // A handler must never block, even if nobody reads.
        writer.set_nonblocking(true)?;
        WAKE_FD.store(writer.as_raw_fd(), Ordering::SeqCst);
        // From here on, dropping `signals` undoes whatever was already installed.
        let mut signals = Self {
            reader,
            _writer: writer,
            replaced: Vec::with_capacity(CANCEL.len() + 1),
            _owner: owner,
        };
        signals.catch(libc::SIGCHLD)?;
        for signal in CANCEL {
            // Under `nohup` the caller asked for the job to survive this signal.
            if !is_ignored(signal)? {
                signals.catch(signal)?;
            }
        }
        Ok(signals)
    }

    fn catch(&mut self, signal: c_int) -> io::Result<()> {
        // SAFETY: `sigaction` is plain data, and all zeroes is a valid value on every platform:
        // no flags, an empty mask and the default handler.
        let mut action: libc::sigaction = unsafe { MaybeUninit::zeroed().assume_init() };
        action.sa_sigaction = on_signal as extern "C" fn(c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART | libc::SA_NOCLDSTOP;
        let old = set_action(signal, Some(&action))?;
        self.replaced.push((signal, old));
        Ok(())
    }

    /// Sleeps until a signal arrives or `limit` has passed.
    pub(crate) fn wait(&mut self, limit: Option<Duration>) -> io::Result<Wake> {
        // Zero would mean "forever".
        let limit = limit.map(|l| l.clamp(Duration::from_millis(1), LONGEST_WAIT));
        self.reader.set_read_timeout(limit)?;
        let mut byte = [0u8];
        match self.reader.read(&mut byte) {
            Ok(0) => Ok(Wake::Nothing),
            Ok(_) => match c_int::from(byte[0]) {
                libc::SIGCHLD => Ok(Wake::Child),
                signal => Ok(Wake::Cancel(signal)),
            },
            Err(e) => match e.kind() {
                io::ErrorKind::WouldBlock
                | io::ErrorKind::TimedOut
                | io::ErrorKind::Interrupted => Ok(Wake::Nothing),
                _ => Err(e),
            },
        }
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        for (signal, old) in self.replaced.drain(..).rev() {
            let _ = set_action(signal, Some(&old));
        }
        WAKE_FD.store(-1, Ordering::SeqCst);
    }
}

/// Installs `action`, or only looks when it is `None`. Returns what was there before.
fn set_action(signal: c_int, action: Option<&libc::sigaction>) -> io::Result<libc::sigaction> {
    let new = action.map_or(ptr::null(), ptr::from_ref);
    let mut old = MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: `new` is null or points to a live `sigaction`, and `old` has room for one.
    if unsafe { libc::sigaction(signal, new, old.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so the kernel has filled in `old`.
    Ok(unsafe { old.assume_init() })
}

fn is_ignored(signal: c_int) -> io::Result<bool> {
    Ok(set_action(signal, None)?.sa_sigaction == libc::SIG_IGN)
}

/// Runs inside a signal handler: only an atomic load, `write` and `errno` are allowed here.
extern "C" fn on_signal(signal: c_int) {
    let fd = WAKE_FD.load(Ordering::SeqCst);
    let Ok(byte) = u8::try_from(signal) else {
        return;
    };
    let errno = errno();
    // SAFETY: the kernel gave a valid pointer to this thread's errno.
    let saved = unsafe { *errno };
    // SAFETY: `write` is async-signal-safe and reads one byte from a live local. A closed or
    // negative descriptor only makes it fail, and a full socket already holds a wake-up.
    let _ = unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
    // SAFETY: as above. The interrupted code must find the errno it was about to read.
    unsafe { *errno = saved };
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
fn errno() -> *mut c_int {
    // SAFETY: takes nothing and always returns this thread's errno.
    unsafe { libc::__error() }
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
fn errno() -> *mut c_int {
    // SAFETY: takes nothing and always returns this thread's errno.
    unsafe { libc::__errno_location() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn reports_children_and_timeouts() {
        let mut signals = Signals::install().unwrap();
        let mut child = Command::new("true").spawn().unwrap();
        while child.try_wait().unwrap().is_none() {
            signals.wait(Some(Duration::from_secs(5))).unwrap();
        }
        // The exit may have been noticed before its byte was read, or other tests may have ended
        // a child of their own. After a pause nothing is left to report.
        while signals.wait(Some(Duration::from_millis(50))).unwrap() == Wake::Child {}
        assert_eq!(signals.wait(Some(Duration::ZERO)).unwrap(), Wake::Nothing);
    }

    #[test]
    fn puts_the_old_handlers_back() {
        let before = set_action(libc::SIGHUP, None).unwrap().sa_sigaction;
        drop(Signals::install().unwrap());
        let _owner = OWNER.lock().unwrap_or_else(PoisonError::into_inner);
        let after = set_action(libc::SIGHUP, None).unwrap().sa_sigaction;
        // Another test may own the handlers while `before` is read, but never while we hold the lock.
        assert_ne!(
            after,
            on_signal as extern "C" fn(c_int) as libc::sighandler_t
        );
        assert!(before == after || before == on_signal as extern "C" fn(c_int) as usize);
    }
}
