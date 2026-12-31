# Changelog

All notable changes. Versions follow [Semantic Versioning](https://semver.org).

## 0.1.0 - 2026-12-31

First release.

### Added

- `runtee -- <cmd>` runs a command, keeps the full log and prints at most 15 lines: the result, the distinct errors as `file:line:column`, and the path of the log.
- Formats of Cargo, rustc, Clippy, nextest, pytest, Jest, Vitest, Go, SwiftPM, xcodebuild, XCTest, Swift Testing, tsc and ESLint, and generic rules for other compilers, linkers, tracebacks and crashes.
- CoreData errors with their reason from the lines below, and uncaught `NSException`s. What a framework logged in a run that passed becomes a note.
- One error for one cause: failures with the same message at the same place are counted, not repeated.
- `--timeout` and `--kill-after` end the whole process group. The exit code is 124, as with GNU `timeout`.
- Exit code 0 with failed tests in the log is called out, together with the tests.
- `runtee inspect` summarizes an existing log, `runtee clean` removes old ones.
- `--json` with a versioned schema, printed by `runtee --schema`.
- `runtee agent-guide` prints a snippet for `AGENTS.md`, `CLAUDE.md` or `.cursorrules`.
- Settings in `~/.config/runtee/config.toml` and `.runtee.toml`, with a security floor that a repository cannot lower: its patterns and its preset cannot hide a failure, and matching them has a time limit.
