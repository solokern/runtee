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
