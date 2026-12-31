# Security

## Reporting a vulnerability

Use [private vulnerability reporting](https://github.com/solokern/runtee/security/advisories/new). Please do not open a public issue. The latest release gets fixes.

## What runtee protects

Build logs contain tokens, paths and source code, and coding agents run commands in repositories that nobody has read yet. So:

| Rule | How |
| --- | --- |
| No shell | `argv` goes to `exec` untouched. `runtee` never builds a command line. |
| Private logs | Files are `0600`, their folder is `0700`. A folder that belongs to somebody else, is a link, or that others can enter is refused. The default folder is made private if it is not. |
| No reading through swapped files | The summary is read from the handle that created the log. Replacing the log with a link changes nothing. |
| No secrets through `inspect` | Paths such as `.env*`, `.ssh`, `.aws`, `*.pem`, `*.key`, `auth.json` or keychains are refused in any letter case, also when they are reached through a linked folder. Links, folders, pipes and devices are refused as well. |
| Nothing left running | A timeout or a cancelled run ends the whole process group. |
| Clean output | Escape sequences and control characters are removed, so a log cannot act on your terminal. |
| `clean` removes only its own files | Only regular files with a name that `runtee` made up, that are old enough, and that no process has locked. |

## The security floor

`.runtee.toml` arrives with `git clone`, so it is not trusted. It may set `max_lines` and `preset`, and add `error_patterns` and `pass_patterns`. Anything else is an error with exit code 3, and the command does not start.

- It cannot move logs, change time limits, turn off process groups, allow secrets or add commands. No key for the last three exists in any layer.
- It cannot change a verdict: patterns affect which lines are quoted, never the exit code or `PASS` and `FAIL`.
- It must be a regular file of at most 64 KiB. Patterns are limited in number and size, and `regex-lite` matches in linear time.

## What it does not do

- `runtee` is not a sandbox. The command has all rights that you have.
- Logs are not redacted. If a command prints a token, it is in the log, and it can be in the summary if the line looks like an error.
- The denylist of `inspect` prevents accidents. An agent that can run `cat` does not need `inspect` to read a file.
- A process that starts its own session survives a timeout.

## Releases

Every release has SHA-256 checksums and a signed SLSA build provenance:

```sh
gh attestation verify runtee-aarch64-apple-darwin.tar.xz --repo solokern/runtee
```

`cargo deny` checks licenses, advisories and sources on every change.
