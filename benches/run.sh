#!/usr/bin/env bash
# Measures runtee on the real logs in benches/logs and on a generated log of 1,000,000 lines.
# Prints Markdown. Takes less than a minute, needs no network. See benches/README.md.
#
#   benches/run.sh                 build a release binary and measure it
#   RUNTEE=/path/to/runtee ...     measure this one instead
#   PYTHON=/path/to/python ...     a Python that has tiktoken, for exact token counts
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."

if [ -z "${RUNTEE-}" ]; then
    cargo build --release --locked --quiet
    RUNTEE=$PWD/target/release/runtee
fi
python=${PYTHON:-python3}
out=$(mktemp -d "${TMPDIR:-/tmp}/runtee-bench.XXXXXX")
trap 'rm -rf "$out"' EXIT
mkdir -m 700 "$out/logs"

# A log that is noise all the way, where every line has a word that looks like trouble.
awk 'BEGIN {
    for (i = 0; i < 1000000; i++) {
        if (i % 100000 == 77777)
            printf "src/module_%d.c:%d:9: error: use of undeclared identifier \047v%d\047\n", i / 100000, i % 900 + 1, i / 100000
        else if (i % 5000 == 42)
            printf "src/legacy_%d.c:%d:5: warning: unused variable \047tmp\047 [-Wunused-variable]\n", i % 7, i % 900 + 1
        else
            printf "[%7d/1000000] cc -O2 -Wall -Iinclude -c src/unit_%06d.c -o build/unit_%06d.o ... done, no errors\n", i + 1, i, i
    }
}' > "$out/stress-1M-lines.log"

if "$python" -c 'import tiktoken' 2> /dev/null; then
    tokenizer='tiktoken, o200k_base'
    count_tokens() {
        "$python" -c 'import sys, tiktoken
text = sys.stdin.buffer.read().decode("utf-8", "replace")
print(len(tiktoken.get_encoding("o200k_base").encode(text, disallowed_special=())))'
    }
else
    tokenizer='estimated as bytes / 4, because tiktoken is not installed'
    count_tokens() { echo $(($(wc -c) / 4)); }
fi

# Counting 100 MB takes minutes, so a large log is extrapolated from its first megabyte.
tokens() {
    local size sample=1000000
    size=$(wc -c < "$1")
    if [ "$size" -le 5000000 ]; then
        count_tokens < "$1"
    else
        awk -v n="$(head -c $sample "$1" | count_tokens)" -v size="$size" -v sample=$sample \
            'BEGIN { printf "%d", n * size / sample }'
    fi
}

# Peak resident memory in MB of a command and what it starts.
peak_rss() {
    case $(uname) in
    Darwin) /usr/bin/time -l "$@" 2>&1 > /dev/null | awk '/maximum resident/ { printf "%.1f", $1 / 1048576 }' ;;
    *) /usr/bin/time -f 'rss %M' "$@" 2>&1 > /dev/null | awk '/^rss/ { printf "%.1f", $2 / 1024 }' ;;
    esac
}

group() { awk -v n="$1" 'BEGIN { s = sprintf("%d", n); while (s ~ /^[0-9][0-9][0-9][0-9]/) { t = "," substr(s, length(s) - 2) t; s = substr(s, 1, length(s) - 3) } print s t }'; }
size() { awk -v n="$1" 'BEGIN { if (n < 1024) printf "%d B", n; else if (n < 1048576) printf "%.1f KB", n / 1024; else printf "%.1f MB", n / 1048576 }'; }
saved() { awk -v a="$1" -v b="$2" 'BEGIN { p = 100 * (1 - b / a); printf (p > 99.95 ? "%.4f%%" : "%.1f%%"), p }'; }

TIMEFORMAT=%R
seconds() { { time "$@" > /dev/null 2>&1; } 2>&1; }

echo "| Log | Lines | Raw | runtee | Smaller | Raw tokens | runtee tokens | Saved | Peak RSS |"
echo "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
for log in benches/logs/*.log "$out/stress-1M-lines.log"; do
    name=$(basename "$log" .log)
    case $name in *-pass) code=0 ;; *) code=1 ;; esac
    # shellcheck disable=SC2016 # The inner shell expands these.
    "$RUNTEE" --log-dir "$out/logs" --label "$name" -- \
        /bin/sh -c 'cat "$1"; exit "$2"' sh "$log" $code > "$out/summary" || true
    raw=$(wc -c < "$log") short=$(wc -c < "$out/summary")
    raw_tokens=$(tokens "$log") about=''
    [ "$raw" -le 5000000 ] || about='~'
    short_tokens=$(tokens "$out/summary")
    # shellcheck disable=SC2016 # Backquotes of Markdown, and the inner shell again.
    printf '| `%s` | %s | %s | %s | %s | %s%s | %s | %s | %s MB |\n' \
        "$name" "$(group "$(wc -l < "$log")")" "$(size "$raw")" "$(size "$short")" "$(saved "$raw" "$short")" \
        "$about" "$(group "$raw_tokens")" "$(group "$short_tokens")" "$(saved "$raw_tokens" "$short_tokens")" \
        "$(peak_rss "$RUNTEE" --log-dir "$out/logs" -- /bin/sh -c 'cat "$1"; exit "$2"' sh "$log" $code)"
done

runs=100
plain() { for ((i = 0; i < runs; i++)); do /usr/bin/true; done; }
wrapped() { for ((i = 0; i < runs; i++)); do "$RUNTEE" --log-dir "$out/logs" -- /usr/bin/true; done; }
overhead=$(for _ in 1 2 3 4 5; do echo "$(seconds plain) $(seconds wrapped)"; done |
    awk -v runs=$runs '{ if (!a || $1 < a) a = $1; if (!b || $2 < b) b = $2 } END { printf "%.1f", (b - a) * 1000 / runs }')
stress=$(for _ in 1 2 3; do seconds "$RUNTEE" --log-dir "$out/logs" -- cat "$out/stress-1M-lines.log"; done | sort -n | head -1)

echo
echo "- Overhead per command: $overhead ms (best of 5 rounds of $runs runs of \`/usr/bin/true\`)"
echo "- 1,000,000 lines: $stress s from start to summary (best of 3)"
echo "- Tokens: $tokenizer"
echo "- Binary: $(size "$(wc -c < "$RUNTEE")"), $("$RUNTEE" --version), $(uname -sm)"
