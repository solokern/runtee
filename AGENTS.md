# Working on runtee

A command runner for coding agents. Rust 2024, two crates: `crates/runtee-core` (library) and `crates/runtee-cli` (the `runtee` program). Read [ARCHITECTURE.md](ARCHITECTURE.md) before a change that spans modules.

## Commands

```sh
cargo test --workspace                                  # about 5 seconds
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
scripts/check-repo.sh                                   # personal data, file length, unsafe, schema
benches/run.sh                                          # the numbers in the README, below a minute
```

All but the last must pass before a commit.

## Rules

- The exit code of the wrapped command is sacred. Nothing in this program may panic, and no failure to summarize may hide it.
- `runtee-core` never prints and never exits.
- `unsafe` only in `crates/runtee-core/src/sys/`, with a `// SAFETY:` comment.
- At most 500 lines per file.
- Never reopen a log by its path. Read through the handle (`LogFile::snapshot`).
- A new key in `.runtee.toml` is a security decision. See the security floor in [SECURITY.md](SECURITY.md).
- Memory must not grow with the log. Anything that collects needs a limit.
- Fixtures are real logs. Never edit one to make a test pass, and never commit one with a home folder, a host name or a device id in it.

## Where things are

| To change | Look at |
| --- | --- |
| How a tool's output is understood | `crates/runtee-core/src/scan/<tool>.rs`, expectations in `crates/runtee-core/tests/formats.rs` |
| Which errors are shown, and in which order | `scan/sink.rs`, `report.rs` |
| Text output | `crates/runtee-cli/src/text.rs` |
| JSON output | `crates/runtee-cli/src/json.rs`, `assets/v1.output.schema.json` and its copy in `schemas/` |
| Flags and help | `crates/runtee-cli/src/args.rs`, `assets/help.txt` |
| The snippet for other projects | `crates/runtee-cli/assets/agent-guide.md`, quoted in the README |
