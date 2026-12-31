//! The only module with `unsafe` code: signals, process groups and the user id.
//!
//! Everything goes through `libc`, so no struct layout or constant is written down here. What std
//! covers stays in std: `Command::process_group` (setpgid), `FileExt::read_at` (pread) and
//! `File::try_lock` (flock).

mod signals;

pub(crate) use signals::{Signals, Wake};

use libc::{c_int, pid_t};
use std::{io, process::Child};

/// The process group that a child leads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Group(pid_t);

impl Group {
    /// The group of a child that was started with `process_group(0)`.
    ///
    /// `None` for ids that `kill` would read as "my own group" or "every process".
    pub(crate) fn led_by(child: &Child) -> Option<Self> {
        let id = pid_t::try_from(child.id()).ok()?;
        (id > 1).then_some(Self(id))
    }

    /// Signals every member. A group that is already gone is not an error.
    pub(crate) fn signal(self, signal: c_int) {
        // SAFETY: `kill` takes plain integers and has no memory effects. `led_by` made sure that
        // the id is above 1, so the negated value names exactly one group.
        let _ = unsafe { libc::kill(-self.0, signal) };
    }

    /// True once no member is left.
    pub(crate) fn is_gone(self) -> bool {
        // SAFETY: as in `signal`. Signal 0 only checks for existence.
        let sent = unsafe { libc::kill(-self.0, 0) };
        sent == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
}

/// The effective user id of this process.
pub(crate) fn user_id() -> u32 {
    // SAFETY: `geteuid` takes nothing, cannot fail and has no side effects.
    unsafe { libc::geteuid() }
}
