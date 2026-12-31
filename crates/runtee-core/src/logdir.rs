//! The private folder for logs, and the logs in it.

#![forbid(unsafe_code)]

use crate::{Error, Result, guard, sys};
use std::{
    collections::hash_map::RandomState,
    env,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    hash::BuildHasher,
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf, absolute},
    process::Stdio,
    time::{Duration, SystemTime},
};

const FOLDER_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;
/// Any access for the group or for everybody.
const OTHERS: u32 = 0o077;

/// A folder that only this user can enter.
#[derive(Clone, Debug)]
pub struct LogDir {
    path: PathBuf,
}

impl LogDir {
    /// `~/Library/Caches/runtee` on macOS, `$XDG_CACHE_HOME/runtee` or `~/.cache/runtee` elsewhere.
    ///
    /// # Errors
    ///
    /// If neither variable holds an absolute path.
    pub fn default_path() -> Result<PathBuf> {
        let folder = |name| env::var_os(name).map(PathBuf::from);
        default_path(folder("HOME"), folder("XDG_CACHE_HOME"))
            .ok_or_else(|| Error::refused("HOME is not an absolute path, so pass --log-dir"))
    }

    /// Opens the default folder, and makes it private if it is not.
    ///
    /// # Errors
    ///
    /// If the path cannot be used, is a link, or belongs to somebody else.
    pub fn open_default() -> Result<Self> {
        let folder = Self::prepare(&Self::default_path()?)?;
        if !folder.is_private()? {
            folder.set_private()?;
        }
        Ok(folder.dir)
    }

    /// Opens a folder that the user picked, and creates it if it is missing.
    ///
    /// # Errors
    ///
    /// As for [`LogDir::open_default`]. An existing folder that others can enter is refused, not
    /// changed: it may be shared on purpose.
    pub fn open(path: &Path) -> Result<Self> {
        let folder = Self::prepare(path)?;
        if !folder.is_private()? {
            let shown = folder.dir.path.display();
            return Err(Error::refused(format!(
                "other users can enter the log folder {shown}. Run chmod 700 on it, or pick another"
            )));
        }
        Ok(folder.dir)
    }

    /// Where the folder is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn prepare(path: &Path) -> Result<OpenDir> {
        let shown = path.display();
        let path = absolute(path).map_err(Error::io(format!("find {shown}")))?;
        // A folder above it may be a link. Find out where that leads before anything is created.
        let existing = path.ancestors().find_map(|p| fs::canonicalize(p).ok());
        if guard::is_secret_path(&path) || existing.is_some_and(|p| guard::is_secret_path(&p)) {
            return Err(Error::refused(format!("{shown} is a place for secrets")));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(Error::io(format!("create {}", parent.display())))?;
        }
        let is_new = match DirBuilder::new().mode(FOLDER_MODE).create(&path) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(Error::io(format!("create the log folder {shown}"))(e)),
        };
        let folder = OpenDir::open(Self { path })?;
        // The umask may have taken away more than it should.
        if is_new && folder.examine()?.mode() & 0o777 != FOLDER_MODE {
            folder.set_private()?;
        }
        Ok(folder)
    }

    /// Creates an empty log with a new name.
    ///
    /// The log is locked, which tells [`clean`](crate::clean) that it is in use. The command's
    /// output shares that lock, so it lasts until the last process has let go of the log.
    ///
    /// # Errors
    ///
    /// If the folder is not writable.
    pub fn create_log(&self) -> Result<LogFile> {
        let shown = self.path.display();
        let context = || Error::io(format!("create a log in {shown}"));
        for attempt in 0..100u32 {
            let path = self.path.join(new_name(attempt));
            let file = OpenOptions::new()
                .read(true)
                .append(true)
                .create_new(true)
                .mode(FILE_MODE)
                .open(&path);
            let file = match file {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                other => other.map_err(context())?,
            };
            // `clean` may have locked and removed the new file before this lock was taken.
            if file.try_lock().is_ok() && guard::leads_to(&path, &file).map_err(context())? {
                return Ok(LogFile { file, path });
            }
        }
        Err(context()(io::ErrorKind::AlreadyExists.into()))
    }
}

/// The folder behind an open handle, so that it cannot be exchanged between a check and a change.
struct OpenDir {
    dir: LogDir,
    handle: File,
}

impl OpenDir {
    /// Refuses links, files, and folders of other users.
    fn open(dir: LogDir) -> Result<Self> {
        let shown = dir.path.display();
        let not_ours =
            || Error::refused(format!("{shown} is a link, or not a folder of this user"));
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(guard::NO_SURPRISES | libc::O_DIRECTORY)
            .open(&dir.path);
        let handle = opened.map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP | libc::ENOTDIR) => not_ours(),
            _ => Error::io(format!("open the log folder {shown}"))(e),
        })?;
        let folder = Self { dir, handle };
        if folder.examine()?.uid() != sys::user_id() {
            return Err(Error::refused(format!(
                "{} belongs to another user",
                folder.dir.path.display()
            )));
        }
        Ok(folder)
    }

    fn examine(&self) -> Result<fs::Metadata> {
        let shown = self.dir.path.display();
        let meta = self.handle.metadata();
        meta.map_err(Error::io(format!("examine {shown}")))
    }

    fn is_private(&self) -> Result<bool> {
        Ok(self.examine()?.mode() & OTHERS == 0)
    }

    fn set_private(&self) -> Result<()> {
        let shown = self.dir.path.display();
        let mode = Permissions::from_mode(FOLDER_MODE);
        let set = self.handle.set_permissions(mode);
        set.map_err(Error::io(format!("make {shown} private")))
    }
}

fn default_path(home: Option<PathBuf>, cache: Option<PathBuf>) -> Option<PathBuf> {
    let absolute = |path: Option<PathBuf>| path.filter(|p| p.is_absolute());
    let caches = if cfg!(target_os = "macos") {
        absolute(home)?.join("Library/Caches")
    } else {
        // The XDG specification says to ignore relative paths.
        absolute(cache).or_else(|| Some(absolute(home)?.join(".cache")))?
    };
    Some(caches.join("runtee"))
}

/// An open log. It is read through this handle and never by its path, because the command could
/// have replaced the file at that path with a link.
#[derive(Debug)]
pub struct LogFile {
    file: File,
    path: PathBuf,
}

impl LogFile {
    /// Where the log was created.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Everything written so far.
    ///
    /// # Errors
    ///
    /// If the size cannot be read.
    pub fn snapshot(&self) -> io::Result<Snapshot<'_>> {
        Snapshot::new(&self.file)
    }

    /// False if the command removed the log, or put something else in its place.
    #[must_use]
    pub fn is_in_place(&self) -> bool {
        guard::leads_to(&self.path, &self.file).unwrap_or(false)
    }

    /// A second handle on the same log, for a child process to write to.
    pub(crate) fn output(&self) -> io::Result<Stdio> {
        Ok(self.file.try_clone()?.into())
    }

    pub(crate) fn append(&mut self, line: &str) -> io::Result<()> {
        io::Write::write_all(&mut self.file, format!("{line}\n").as_bytes())
    }
}

/// A file from its start to the length it had when the snapshot was taken.
///
/// It keeps its own position, so a process left in the background can go on writing to the same
/// file without moving it.
#[derive(Debug)]
pub struct Snapshot<'a> {
    file: &'a File,
    position: u64,
    len: u64,
}

impl<'a> Snapshot<'a> {
    /// Remembers the current length of `file`.
    ///
    /// # Errors
    ///
    /// If the size cannot be read.
    pub fn new(file: &'a File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self {
            file,
            position: 0,
            len,
        })
    }

    /// The size of the snapshot in bytes.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.len
    }
}

impl Read for Snapshot<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.position);
        let room = usize::try_from(left).map_or(buffer.len(), |left| left.min(buffer.len()));
        let (target, _) = buffer.split_at_mut(room);
        let read = self.file.read_at(target, self.position)?;
        self.position += read as u64;
        Ok(read)
    }
}

/// `runtee-20261231T235959Z-0a1b2c3d.log`
fn new_name(attempt: u32) -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let random = RandomState::new().hash_one((std::process::id(), attempt)) & 0xffff_ffff;
    format!("runtee-{}-{random:08x}.log", utc(now.unwrap_or_default()))
}

/// The name without its extension, if this program made it up.
pub(crate) fn stem_of(name: &str) -> Option<&str> {
    let stem = name
        .strip_suffix(".log")
        .or_else(|| name.strip_suffix(".meta"))?;
    let (date, random) = stem.strip_prefix("runtee-")?.split_once('-')?;
    let shape = |text: &str, form: &str| {
        text.len() == form.len()
            && text.bytes().zip(form.bytes()).all(|(b, f)| match f {
                b'9' => b.is_ascii_digit(),
                b'f' => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
                fixed => b == fixed,
            })
    };
    (shape(date, "99999999T999999Z") && shape(random, "ffffffff")).then_some(stem)
}

/// The date by Howard Hinnant's `civil_from_days`, which needs no time zone database.
fn utc(since_epoch: Duration) -> String {
    let seconds = since_epoch.as_secs();
    let (days, rest) = (seconds / 86_400 + 719_468, seconds % 86_400);
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch(name: &str) -> PathBuf {
        let path = env::temp_dir().join(format!("runtee-core-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn dates() {
        let at = |seconds| utc(Duration::from_secs(seconds));
        assert_eq!(at(0), "19700101T000000Z");
        assert_eq!(at(951_782_400), "20000229T000000Z");
        assert_eq!(at(1_798_761_599), "20261231T235959Z");
        assert_eq!(at(4_107_542_400), "21000301T000000Z");
    }

    #[test]
    fn only_our_names_are_recognized() {
        let name = new_name(0);
        assert_eq!(stem_of(&name), name.strip_suffix(".log"));
        assert!(stem_of("runtee-20261231T235959Z-0a1b2c3d.meta").is_some());
        for name in [
            "notes.log",
            "runtee-notes.log",
            "runtee-20261231T235959Z-0a1b2c3d.txt",
            "runtee-20261231T235959Z-0A1B2C3D.log",
            "runtee-20261231-235959Z-0a1b2c3d.log",
            "xruntee-20261231T235959Z-0a1b2c3d.log",
            "runtee-20261231T235959Z-0a1b2c3d.log.log",
        ] {
            assert_eq!(stem_of(name), None, "{name}");
        }
    }

    #[test]
    fn default_folder() {
        let path = |p: &str| Some(PathBuf::from(p));
        let got = default_path(path("/home/dev"), path("/cache")).unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(got, Path::new("/home/dev/Library/Caches/runtee"));
        } else {
            assert_eq!(got, Path::new("/cache/runtee"));
            let got = default_path(path("/home/dev"), path("relative")).unwrap();
            assert_eq!(got, Path::new("/home/dev/.cache/runtee"));
        }
        assert_eq!(default_path(path("relative"), None), None);
        assert_eq!(default_path(None, None), None);
    }

    #[test]
    fn a_snapshot_ignores_later_writes() {
        let folder = LogDir::open(&scratch("snapshot")).unwrap();
        let mut log = folder.create_log().unwrap();
        log.append("one two").unwrap();
        // A process started by the command shares this very file description.
        let mut background = log.file.try_clone().unwrap();
        let mut snapshot = log.snapshot().unwrap();
        let mut start = [0; 3];
        snapshot.read_exact(&mut start).unwrap();
        background.write_all(b"three").unwrap();
        let mut rest = String::new();
        snapshot.read_to_string(&mut rest).unwrap();
        assert_eq!((&start, rest.as_str()), (b"one", " two\n"));
        assert!(log.is_in_place());
        fs::remove_dir_all(folder.path()).unwrap();
        assert!(!log.is_in_place());
    }

    #[test]
    fn unsafe_folders_are_refused() {
        let path = scratch("shared");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(LogDir::open(&path), Err(Error::Refused(_))));
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o755);

        let link = path.join("link");
        std::os::unix::fs::symlink(env::temp_dir(), &link).unwrap();
        assert!(matches!(LogDir::open(&link), Err(Error::Refused(_))));
        let secret = path.join(".ssh");
        assert!(matches!(LogDir::open(&secret), Err(Error::Refused(_))));
        assert!(!secret.exists());
        let file = path.join("file");
        fs::write(&file, "x").unwrap();
        assert!(matches!(LogDir::open(&file), Err(Error::Refused(_))));

        // The path looks harmless, but goes through a link into a place for secrets.
        fs::create_dir(&secret).unwrap();
        let innocent = path.join("cache");
        std::os::unix::fs::symlink(&secret, &innocent).unwrap();
        for below in ["logs", "a/b/logs"] {
            let refused = LogDir::open(&innocent.join(below));
            assert!(matches!(refused, Err(Error::Refused(_))), "{below}");
        }
        assert_eq!(fs::read_dir(&secret).unwrap().count(), 0);
        fs::remove_dir_all(&path).unwrap();
    }
}
