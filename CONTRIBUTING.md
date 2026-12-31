# Contributing

Bug reports with a log are the most useful contribution. Remove private data first, then attach the smallest log that gives a wrong summary.

## Before a pull request

```sh
scripts/check-repo.sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

CI runs the same on macOS and Linux, with musl and with Rust 1.89.

## Rules

- No file above 500 lines.
- No `unsafe` outside of `crates/runtee-core/src/sys/`, and a `// SAFETY:` comment on each use there.
- No `unwrap`, `expect`, `panic!` or indexing outside of tests. A panic would replace the exit code of the command.
- A new dependency needs a reason that is longer than its code.
- Real logs only. A parser that was written against an imagined log is wrong.
- Fix a bug together with a test that fails without the fix.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org).

[ARCHITECTURE.md](ARCHITECTURE.md) explains how the parts fit together and how to add a tool.

## Changing the JSON

Edit `crates/runtee-cli/assets/v1.output.schema.json` and copy it to `schemas/`. New fields are fine. Anything else needs a new `schema_version`.

## Releasing

1. Set the version in `Cargo.toml`, in `[workspace.package]` and for `runtee-core` in `[workspace.dependencies]`.
2. Draft the section with `git cliff --unreleased --tag vX.Y.Z --prepend CHANGELOG.md`, then edit it for readers.
3. Run `benches/run.sh` and update the table in the README if the numbers moved.
4. Merge, then push the tag `vX.Y.Z`. [`dist`](https://axodotdev.github.io/cargo-dist) builds four targets, checksums, attestations, the installer and the Homebrew formula. That last step needs the secret `HOMEBREW_TAP_TOKEN`.
5. `cargo publish -p runtee-core`, then `cargo publish -p runtee`.

`.github/workflows/release.yml` is generated. Change `dist-workspace.toml` and run `dist generate`.

Contributions are licensed under MIT and Apache-2.0, like the rest.
