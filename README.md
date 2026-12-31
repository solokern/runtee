# runtee: build and test output for AI coding agents, in 15 lines

**Run any build or test through `runtee`. Your agent reads the result and the exact `file:line` errors, and the full log stays on disk.**

[![CI](https://github.com/solokern/runtee/actions/workflows/ci.yml/badge.svg)](https://github.com/solokern/runtee/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/runtee.svg)](https://crates.io/crates/runtee)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-orange.svg)](rust-toolchain.toml)

A failing test run can cost a coding agent 38,891 tokens, and they stay in its context until the end of the session. Most of that is progress output, passing tests and backtraces. `runtee` is a small Rust program for macOS and Linux that runs the command, reads the log once and prints what matters. It works with Claude Code, Codex, Cursor, Aider and anything else that can run a command.

## Before and after

The test suite of [ripgrep](https://github.com/BurntSushi/ripgrep), with one bug added to it.

**Before:** `cargo test --workspace --no-fail-fast` prints 3,151 lines, 38,891 tokens. The bug is in line 416, long before the end that `tail` would show:

```
---- pathutil::tests::ext3 stdout ----

thread 'pathutil::tests::ext3' (29405556) panicked at crates/globset/src/pathutil.rs:104:5:
assertion `left == right` failed
  left: Some([46, 114, 115])
 right: Some([46, 46, 114, 115])
```

**After:** `runtee -- cargo test --workspace --no-fail-fast` prints this, about 380 tokens (replayed from the recorded log, so the time is not that of the tests):

```
FAIL cargo test (exit 101, 0.0s): 812 passed, 291 failed, 3 skipped, 9 warnings
crates/globset/src/pathutil.rs:104:5: pathutil::tests::ext3: assertion `left == right` failed
    left: Some([46, 114, 115]) | right: Some([46, 46, 114, 115])
tests/util.rs:319:44: binary::after_match1_implicit_quiet: called `Result::unwrap()` on an `Err` value: Os { code: 2, kind: NotFound, message: "No such file or directory" } (x273)
tests/util.rs:296:42: binary::after_match1_stdin: called `Result::unwrap()` on an `Err` value: Os { code: 2, kind: NotFound, message: "No such file or directory" } (x4)
tests/util.rs:349:38: feature::f1207_auto_encoding: called `Result::unwrap()` on an `Err` value: Os { code: 2, kind: NotFound, message: "No such file or directory" } (x6)
tests/util.rs:370:35: feature::f1_replacement_encoding: called `Result::unwrap()` on an `Err` value: Os { code: 2, kind: NotFound, message: "No such file or directory" } (x7)
log: ~/Library/Caches/runtee/runtee-20261231T094701Z-cbfb7fe1.log (132.8 KB, 3,151 lines)
```

291 failed tests have five causes. The first line is the bug. The others are a second problem that this run also hit, `rg` not being where the tests expect it, and it is listed once per place instead of 290 times.

A run that passes takes two lines:

```
PASS cargo test (0.0s): 770 passed, 0 failed, 1 skipped, 9 warnings
log: ~/Library/Caches/runtee/runtee-20261231T094701Z-3a4cf309.log (40.1 KB, 979 lines)
```

## Install

```sh
brew install solokern/tap/runtee
```

```sh
cargo install runtee --locked
```

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/solokern/runtee/releases/latest/download/runtee-installer.sh | sh
```

One program of less than 1 MB that needs nothing else, for macOS and Linux on arm64 and x86_64. Every release has SHA-256 checksums and a [build provenance](SECURITY.md#releases) that you can verify.

## Tell your agent

Add this to `AGENTS.md`, `CLAUDE.md` or `.cursorrules`. `runtee agent-guide` prints it, so `runtee agent-guide >> AGENTS.md` does the job.

````markdown
## Builds and tests

Run every build, test, lint and type check through `runtee`:

```sh
runtee --timeout 600 -- cargo test
```

- It prints the result, the distinct errors as `file:line:column: message`, and the path of the full log. The exit code is the command's own; 124 means that the time limit was hit.
- `(x12)` after an error means that the log has it 12 times, often from different tests. Fix it once.
- Do not pipe the command into `tail`, `head` or `grep`. That hides the first error and the exit code.
- Need more? Do not run the command again. Use `runtee inspect --max-lines 60 <log-path>`, or search the log file.
- Everything after `--` is one program with its arguments. For pipes or `&&`, use `-- sh -c '...'`.
- Add `--json` for one JSON object (`runtee --schema` describes it).
````

## Benchmark

Real logs of real projects and one generated stress log, replayed by [`benches/run.sh`](benches/run.sh). [How it is measured](benches/README.md).

| Log | Lines | Raw | runtee | Smaller | Raw tokens | runtee tokens | Saved | Peak RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `cargo-fail` | 3,151 | 132.8 KB | 1.0 KB | 99.2% | 38,891 | 379 | 99.0% | 2.2 MB |
| `cargo-pass` | 979 | 40.1 KB | 205 B | 99.5% | 11,650 | 89 | 99.2% | 2.0 MB |
| `jest-fail` | 1,785 | 100.9 KB | 1.3 KB | 98.7% | 22,438 | 361 | 98.4% | 2.0 MB |
| `pytest-fail` | 850 | 61.3 KB | 531 B | 99.2% | 17,040 | 201 | 98.8% | 2.0 MB |
| `xcodebuild-fail` | 600 | 59.9 KB | 456 B | 99.3% | 17,481 | 175 | 99.0% | 2.0 MB |
| `stress-1M-lines` | 1,000,000 | 100.1 MB | 763 B | 99.9993% | ~40,891,684 | 283 | 99.9993% | 2.0 MB |

- Overhead per command: 1.8 ms (best of 5 rounds of 100 runs of `/usr/bin/true`)
- 1,000,000 lines: 0.515 s from start to summary (best of 3)
- Tokens: tiktoken, o200k_base
- Binary: 799.1 KB, runtee 0.1.0, Darwin arm64

## Usage

```
runtee [options] -- <cmd> [args...]    run it, print a summary, keep the full log
runtee inspect [options] <log-path>    summarize an existing log: --json, --max-lines, --preset
runtee clean [options]                 remove old logs: --older-than-hours 24, --log-dir, --json
runtee config --show [--json]          settings in effect, and who set them
runtee --schema                        JSON Schema of the --json output
runtee agent-guide                     snippet for AGENTS.md, CLAUDE.md or .cursorrules
```

| Option | Meaning | Default |
| --- | --- | --- |
| `--json` | One JSON object instead of text | off |
| `--max-lines <n>` | Length of the summary, 3 to 200 | 15 |
| `--timeout <sec>` | Stop the command and everything it started after this time | none |
| `--kill-after <sec>` | Grace between TERM and KILL | 5 |
| `--preset <name>` | Look for the format of one tool only | `auto` |
| `--log-dir <dir>` | Where to keep logs, a folder that only you can enter | see below |
| `--label <name>` | Name to show instead of the command | the command |

Logs go to `~/Library/Caches/runtee` on macOS and to `$XDG_CACHE_HOME/runtee` or `~/.cache/runtee` on Linux.

### Which tools does it understand?

| Preset | Formats |
| --- | --- |
| `cargo` | Cargo, rustc, Clippy, the test harness, doctests, nextest |
| `pytest` | pytest in its long, short, line and native styles |
| `jest`, `vitest` | Test failures and suites that do not load |
| `go` | `go build`, `go vet`, `go test`, panics |
| `swift` | SwiftPM, xcodebuild, XCTest, Swift Testing |
| `tsc`, `eslint` | Plain and pretty output |
| `generic` | `file:line:column: error` of any compiler, linker errors, Python and Node tracebacks, crashes |

With `auto`, all of them are tried on every line, so a `make` that runs several tools works too. If nothing is recognized, you get the last lines of the output.

### Exit codes

The exit code is always that of the command. `runtee` adds a few of its own:

| Code | Meaning |
| --- | --- |
| `2` | Wrong usage of `runtee` |
| `3` | Refused by a safety rule or a configuration file |
| `124` | The time limit was reached |
| `125` | Internal error |
| `126` | The command exists but cannot be executed |
| `127` | The command was not found |
| 128+N | Signal N ended the command |

### JSON

`runtee --json -- pytest -v` prints one line. Formatted and shortened:

```json
{
  "schema_version": 1,
  "kind": "run",
  "ok": false,
  "exit_code": 1,
  "signal": null,
  "timed_out": false,
  "duration_ms": 10,
  "label": "pytest",
  "runner": "pytest",
  "tests": { "passed": 623, "failed": 4, "skipped": 23 },
  "warnings": 0,
  "errors_total": 2,
  "errors_uncounted": false,
  "errors": [{
    "file": "tests/test_utils.py",
    "line": 510,
    "column": null,
    "test": "test_make_default_short_help[-equal length, no dot]",
    "message": "AssertionError: assert '123 567...' == '123 567 90'",
    "detail": ["- 123 567 90", "+ 123 567..."],
    "count": 2
  }],
  "notes": [],
  "tail": [],
  "log": {
    "path": "~/Library/Caches/runtee/runtee-20261231T094701Z-1973e811.log",
    "bytes": 62787,
    "lines": 850
  }
}
```

[`schemas/v1.output.schema.json`](schemas/v1.output.schema.json) describes every field. Within version 1, fields can be added but never change.

## Configuration

Later layers win: defaults, `~/.config/runtee/config.toml`, `.runtee.toml` in the repository, flags. `runtee config --show` prints the result and where each value comes from.

```toml
# ~/.config/runtee/config.toml
max_lines = 20
timeout = 900
kill_after = 10
```

```toml
# .runtee.toml, committed to a repository
preset = "auto"
max_lines = 15
# Named groups: file, line, column, message. All are optional.
error_patterns = ['^LINT (?<file>\S+):(?<line>\d+) (?<message>.+)$']
# Not quoted just because they look like an error.
pass_patterns = ['^0 errors found']
```

### The security floor

A repository's `.runtee.toml` comes from whoever wrote the repository, so it can only change what a summary looks like: `max_lines`, `preset` and patterns. None of them can hide a compiler error, a failed test or a test total, or turn `FAIL` into `PASS`. If it tries to move logs, change time limits or add anything else, `runtee` stops with exit code 3 before it starts the command. No file and no flag can turn off process groups, private logs or the list of secret files. [SECURITY.md](SECURITY.md) has the details.

## Questions

### Why not `tail`, `tee` or `timeout`?

| | What the agent reads | Exit code | Full log | After a time limit |
| --- | --- | --- | --- | --- |
| `cargo test \| tail -50` | The end. The first error is usually further up | That of `tail` | Gone | No limit |
| `cargo test \| tee log` | Everything | That of `tee`, without `pipefail` | Kept, until you remove it | No limit |
| `timeout 600 cargo test` | Everything | The command's own, or 124 | Gone | Ends the process group |
| `runtee --timeout 600 -- cargo test` | The result and the distinct errors, at most 15 lines | The command's own, or 124 | Kept, private, and removed by `runtee clean` | Ends the process group and shows the last lines |

After `tail`, an agent that needs more has to run everything again. With `runtee`, the full log is still there: `runtee inspect --max-lines 60 <log-path>`.

### What if a script swallows the exit code?

`cargo test || true` exits with 0. `runtee` passes that on, but adds `note: exit code 0, but the log reports 2 failed tests` and shows which ones.

### Does it lose information?

No. The command writes straight to the log file, byte for byte. Only the summary is short.

### What happens when a command hangs?

With `--timeout 600`, the whole process group gets TERM, and KILL if any of it is still there five seconds later. The summary shows the last lines of output, and the exit code is 124.

### How much memory does it need?

2.0 MB for a log of 1,000,000 lines, about the same as for an empty one. The log is read once in small pieces.

### Can I use it as a library?

Yes, as [`runtee-core`](crates/runtee-core). It never prints and never exits.

## More

[Architecture](ARCHITECTURE.md) · [Security](SECURITY.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [llms.txt](llms.txt)

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), as you prefer.
