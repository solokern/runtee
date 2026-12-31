//! Removing old logs, and nothing but old logs.

#![forbid(unsafe_code)]

use crate::{Error, LogDir, Result, guard, logdir::stem_of};
use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

/// What [`clean`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// Logs that are gone.
    pub removed: u64,
    /// Their total size in bytes.
    pub freed_bytes: u64,
    /// Logs that are too young.
    pub kept: u64,
    /// Old logs that some process still holds open.
    pub in_use: u64,
}

/// Removes logs last written more than `older_than` ago.
///
/// Only regular files with a name that this program made up are touched. A log that is still
/// locked by a running command, or by a process it left behind, stays.
///
/// # Errors
///
/// If the folder cannot be read or a log cannot be removed.
pub fn clean(folder: &LogDir, older_than: Duration) -> Result<Cleaned> {
    let shown = folder.path().display();
    let entries = fs::read_dir(folder.path()).map_err(Error::io(format!("list {shown}")))?;
    let mut done = Cleaned::default();
    for entry in entries {
        let entry = entry.map_err(Error::io(format!("list {shown}")))?;
        let name = entry.file_name();
        if name.to_str().and_then(stem_of).is_none() {
            continue;
        }
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "log") {
            clean_log(&path, older_than, &mut done)?;
        } else if !path.with_extension("log").exists() && is_old(&path, older_than) {
            // A record whose log was removed by hand.
            remove(&path)?;
        }
    }
    Ok(done)
}

fn clean_log(path: &Path, older_than: Duration, done: &mut Cleaned) -> Result<()> {
    // A link, a pipe, or gone since the listing: not ours to remove.
    let Ok(file) = guard::open_regular(path) else {
        return Ok(());
    };
    let context = || Error::io(format!("examine {}", path.display()));
    let meta = file.metadata().map_err(context())?;
    if age(&meta) < older_than {
        done.kept += 1;
        return Ok(());
    }
    // An error means that nobody can tell, so the log stays as well.
    if file.try_lock().is_err() {
        done.in_use += 1;
        return Ok(());
    }
    if guard::leads_to(path, &file).map_err(context())? {
        remove(path)?;
        remove(&path.with_extension("meta"))?;
        done.removed += 1;
        done.freed_bytes += meta.len();
    }
    Ok(())
}

fn is_old(path: &Path, older_than: Duration) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && age(&meta) >= older_than)
}

/// Zero for a file from the future.
fn age(meta: &fs::Metadata) -> Duration {
    let modified = meta.modified().unwrap_or_else(|_| SystemTime::now());
    SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default()
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(Error::io(format!("remove {}", path.display()))(e))
        }
        _ => Ok(()),
    }
}
