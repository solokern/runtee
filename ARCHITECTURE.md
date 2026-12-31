# Architecture

`runtee` does four things in a row: run a command, keep its log, read the log once, print a few lines.

```
argv ──▶ runtee (cli) ──▶ exec::run ──▶ child, in its own process group
             │                              │ stdout and stderr
             │                              ▼
             │                    0600 log in a 0700 folder
             │                              │ pread on the handle that created it
             ▼                              ▼
       text or JSON  ◀── Report ◀── scan::summarize ──▶ one parser per tool
```

## Crates

| Crate | Job | Rules |
| --- | --- | --- |
| `runtee-core` | Runs commands, keeps logs, reads logs | Never prints, never exits, never panics |
| `runtee` (`crates/runtee-cli`) | Arguments, configuration, text, JSON, exit codes | No knowledge of log formats or signals |

### `runtee-core`

| Module | Job |
| --- | --- |
| `exec` | Starts the command, waits, enforces the time limit, ends the group |
| `sys` | The only `unsafe` code: `kill`, `sigaction`, a signal handler, `geteuid` |
| `logdir` | Creates the private folder and the logs, reads a log through its open handle |
| `record` | A small `.meta` file with the exit code, so that `inspect` can repeat a result |
| `clean` | Removes old logs that nobody is using |
| `guard` | What `inspect` may open: the denylist, and regular files only |
| `scan` | One pass over a log. `scan/<tool>.rs` holds one parser per tool, `sink` collects what they find |
| `report` | Passed or failed, and what fits into N lines |
| `patterns` | Extra patterns from configuration files, with limits on size and time |
| `text`, `location`, `runner` | Lines without escape sequences, `file:line:column`, tool names |

## Decisions

**The child writes to the file itself.** There is no pipe and no copying thread. Nothing is lost if `runtee` is killed, the order of stdout and stderr is what the kernel saw, and a background process that keeps the output open cannot block the summary.

**The log is never reopened by its path.** The command runs as the same user, so it could replace the log with a link to something private. The summary comes from the handle that created the file. `Snapshot` reads with `pread` up to the length at the time of exit, so it does not share a file position with processes that are still writing.

**Signals arrive through a socket pair.** It is created once and never closed, so a handler that runs late cannot write into some other file. The handler writes one byte. The main thread waits for that byte with a time limit, which covers "child ended", "cancel" and "timeout" in one place without a polling loop. Only the end of a *group* has to be polled, every 15 ms, because no kernel reports it.

**A timeout ends everything.** TERM goes to the group, followed by CONT, because a stopped process cannot act on TERM. What is left after `--kill-after` gets KILL, repeatedly, because a process that is just being forked can miss it. The id of the group is reserved as long as its leader has not been collected or a member is left, and nothing is sent to it after that. A process that moves itself to another group or session escapes, as it does from GNU `timeout`.

**Parsers take turns.** Each line goes to the parser that is in the middle of something, then to the others in a fixed order until one claims it. That is how one `make` log can hold pytest *and* tsc errors. A single scan for telling words (`error`, `fail`, `panic`, …) lets most lines skip the expensive part.

**Patterns come second.** `.runtee.toml` arrives with a `git clone`, so its patterns only see what the parsers make of a line, and never keep a line from them. `Summary::evidence` holds the strongest sign of a failure that the built-in rules found. The verdict on a log without an exit code depends on that and on the test totals alone.

**Errors are ranked, then deduplicated, then cut.** A cause with a place beats a bare "test failed", which beats a match of a configured pattern, which beats what a framework logged and may have survived, such as `CoreData: error:`, which beats a line that merely looks like an error. The same message at the same place is one error, no matter how many tests ran into it. The first 100 are kept, about 5,000 are counted, and the summary says "or more" beyond that.

**The exit code is the verdict.** The log never turns a failure into a pass. If the exit code is 0 but the log reports failed tests, a note says so and the tests are listed.

**Memory is constant.** 64 KiB read buffer, 8 KiB per line, 10 lines of tail, 100 errors. [`benches/run.sh`](benches/run.sh) measures it.

**Few dependencies.** `libc` and `regex-lite` in the library; `serde`, `serde_json` and `toml` in the program. Argument parsing, dates and escape sequences are small enough to own.

## Adding a tool

1. Capture a real failing and a real passing log. Replace home folders with `/home/dev` and project folders with `/work`. Put them in `crates/runtee-core/tests/fixtures/`.
2. Add a `Runner`, and a parser in `crates/runtee-core/src/scan/`.
3. Write down in `crates/runtee-core/tests/formats.rs` what a reader needs to know from that log, before you look at what the parser says.
4. Add the name to `--preset` in the help, the README and the schema.

## JSON

`schemas/v1.output.schema.json` describes every object. Within `schema_version` 1, fields may be added but not removed, renamed or given another meaning.
