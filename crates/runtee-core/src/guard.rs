//! What `inspect` may open: regular files that do not look like secrets.

#![forbid(unsafe_code)]

use crate::{Error, Result};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path},
};

// All lists are in lower case and match any component of a path.
const NAMES: [&str; 18] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".git",
    ".kube",
    ".docker",
    "keychains",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".htpasswd",
    ".git-credentials",
    ".pgpass",
    ".vault-token",
    "application_default_credentials.json",
    "auth.json",
    "credentials.json",
    "secrets.json",
];
const PREFIXES: [&str; 9] = [
    ".claude.json",
    ".env",
    ".secret",
    ".credential",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    "terraform.tfstate",
];
const SUFFIXES: [&str; 18] = [
    ".env",
    ".pem",
    ".p8",
    ".key",
    ".p12",
    ".pfx",
    ".jks",
    ".keystore",
    ".kdbx",
    ".mobileprovision",
    ".gpg",
    ".age",
    ".secret",
    ".secrets",
    ".credentials",
    ".tfstate",
    ".tfvars",
    ".tfvars.json",
];
/// Coding agents keep their sign-in and past sessions here.
const AGENTS: [&str; 3] = [".claude", ".codex", ".gemini"];
/// Except for this folder in them, which holds ordinary checkouts of repositories.
const CHECKOUTS: &str = "worktrees";
/// A file with an ordinary name in a folder that gives it away.
const PAIRS: [(&str, &str); 1] = [("gh", "hosts.yml")];
/// Google Cloud keys: `service-account-prod.json`.
const SERVICE_ACCOUNT: (&str, &str) = ("service-account", ".json");
/// Matches `login.keychain` as well as `login.keychain-db`.
const PARTS: [&str; 1] = [".keychain"];

/// Never follow a link in the last component, and never wait for a pipe to be written to.
pub(crate) const NO_SURPRISES: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;

/// True if any component of the path is a well-known place for secrets.
///
/// Case does not matter, because on most Macs `.ENV` opens `.env`. No configuration can shorten
/// this list.
///
/// ```
/// use runtee_core::is_secret_path;
///
/// assert!(is_secret_path("/home/dev/.SSH/config".as_ref()));
/// assert!(!is_secret_path("build/environment.log".as_ref()));
/// ```
#[must_use]
pub fn is_secret_path(path: &Path) -> bool {
    let lower = |component: Component<'_>| component.as_os_str().to_string_lossy().to_lowercase();
    let names: Vec<_> = path.components().map(lower).collect();
    // `worktrees/..` leads right back.
    let climbs = names.iter().any(|name| name == "..");
    let next = names.iter().skip(1).map(Some).chain([None]);
    names.iter().zip(next).any(|(name, next)| {
        let next = next.map_or("", String::as_str);
        let is_checkout = next == CHECKOUTS && !climbs;
        NAMES.contains(&name.as_str())
            || (AGENTS.contains(&name.as_str()) && !is_checkout)
            || PAIRS.contains(&(name, next))
            || PREFIXES.iter().any(|p| name.starts_with(p))
            || SUFFIXES.iter().any(|s| name.ends_with(s))
            || PARTS.iter().any(|p| name.contains(p))
            || (name.starts_with(SERVICE_ACCOUNT.0) && name.ends_with(SERVICE_ACCOUNT.1))
    })
}

/// Opens a log for reading. Refuses secrets, links, folders, pipes and devices.
///
/// # Errors
///
/// [`Error::Refused`] for a path on the denylist, given directly or reached through a linked
/// folder, and for anything but a regular file. [`Error::Io`] if the file cannot be opened.
pub fn open_log(path: &Path) -> Result<File> {
    let shown = path.display();
    let secret = || Error::refused(format!("{shown} looks like a secret file"));
    if is_secret_path(path) {
        return Err(secret());
    }
    // Opening comes first, because it is what tells a link from a missing file. Nothing is read.
    let file = open_regular(path)?;
    let context = || Error::io(format!("open {shown}"));
    let real = fs::canonicalize(path).map_err(context())?;
    if is_secret_path(&real) {
        return Err(secret());
    }
    if !leads_to(&real, &file).map_err(context())? {
        return Err(Error::refused(format!("{shown} was replaced just now")));
    }
    Ok(file)
}

/// Opens a regular file and nothing else, without following a link in its last component.
///
/// # Errors
///
/// [`Error::Refused`] for a link, folder, pipe or device, [`Error::Io`] if opening fails.
pub fn open_regular(path: &Path) -> Result<File> {
    let shown = path.display();
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(NO_SURPRISES)
        .open(path);
    let file = opened.map_err(|e| match e.raw_os_error() {
        Some(libc::ELOOP) => Error::refused(format!("{shown} is a symbolic link")),
        _ => Error::io(format!("open {shown}"))(e),
    })?;
    let meta = file
        .metadata()
        .map_err(Error::io(format!("examine {shown}")))?;
    if !meta.is_file() {
        return Err(Error::refused(format!("{shown} is not a regular file")));
    }
    Ok(file)
}

/// True while `path` still leads to this open file.
pub(crate) fn leads_to(path: &Path, file: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let open = file.metadata()?;
    match fs::symlink_metadata(path) {
        Ok(there) => Ok((there.dev(), there.ino()) == (open.dev(), open.ino())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_in_any_case() {
        for path in [
            "/a/.env",
            "/a/.env.local",
            "/a/.ENV",
            "/a/prod.env",
            "/h/.ssh/config",
            "/h/.aws/credentials",
            "/h/.gnupg/x",
            "/h/.Codex/config.toml",
            "/h/.kube/config",
            "/h/.docker/config.json",
            "/h/library/Keychains/notes.log",
            "/h/login.keychain-db",
            "/h/login.keychain",
            "/h/ID_RSA",
            "/h/id_ed25519.pub",
            "/h/id_ecdsa_sk",
            "/h/id_dsa",
            "/a/x.PEM",
            "/a/x.p8",
            "/a/x.key",
            "/a/x.p12",
            "/a/x.pfx",
            "/a/x.jks",
            "/a/x.keystore",
            "/a/x.kdbx",
            "/a/x.mobileprovision",
            "/h/.netrc",
            "/h/.npmrc",
            "/h/.pypirc",
            "/h/.git-credentials",
            "/a/Auth.json",
            "/a/credentials.json",
            "/a/service-account-prod.json",
            "/h/.config/gcloud/Application_Default_Credentials.json",
            "/h/.claude/settings.json",
            "/h/.claude/projects/x.jsonl",
            "/h/.claude.json",
            "/h/.claude.json.backup",
            "/h/.gemini/oauth_creds.json",
            "/h/.pgpass",
            "/h/.vault-token",
            "/h/.config/gh/hosts.yml",
            "/a/prod.tfvars",
            "/a/prod.auto.tfvars.json",
            "/a/terraform.tfstate",
            "/a/terraform.tfstate.backup",
            "/a/.terraform/prod.tfstate",
            "/a/.claude/worktrees/x/.env",
            "/a/.claude/worktrees/../settings.json",
            "/a/.claude/worktrees.json",
            "/a/.claude",
        ] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn ordinary_logs() {
        for path in [
            "/a/build.log",
            "/a/environment.log",
            "/a/keys.txt",
            "/a/author.json",
            "/a/.github/run.log",
            "/a/.claude/worktrees/fix-1/build.log",
            "/h/.codex/worktrees/ab12/shop/build.log",
            "/a/claude.log",
            "/etc/ansible/hosts.yml",
            "/a/gh/run.log",
            "/a/terraform.log",
        ] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
    }
}
