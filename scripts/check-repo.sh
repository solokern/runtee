#!/usr/bin/env bash
# Rules that the compiler cannot check. CI runs this, and so should you before a commit.
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."

failed=0
fail() {
    printf 'check-repo: %s\n' "$1" >&2
    [ -z "${2-}" ] || printf '%s\n' "$2" | cut -c1-200 | sed 's/^/    /' >&2
    failed=1
}

files=()
while IFS= read -r -d '' file; do
    if [ -f "$file" ] && [ ! -L "$file" ]; then files+=("$file"); fi
done < <(git ls-files -z --cached --others --exclude-standard)

# Logs from a real machine are full of these. Put /work and /home/dev there instead.
# forbid <what> <pattern> [<allowed>]
forbid() {
    local found
    found=$(grep -InoE -e "$2" -- "${files[@]}" /dev/null || true)
    if [ -n "${3-}" ]; then found=$(printf '%s\n' "$found" | grep -vE -e "$3" || true); fi
    [ -z "$found" ] || fail "$1" "$found"
}
forbid "home folder of a real user" '/(Users|home)/[A-Za-z0-9._-]+' ':/home/(dev|linuxbrew)$'
forbid "temporary folder of a real machine" '/var/folders/[a-z0-9]|/private/(tmp|var)/[a-z]|/tmp/[a-z0-9-]+/(proj|src|work)'
forbid "email address" '[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}' \
    '@(users\.noreply\.github\.com|noreply\.github\.com|example\.(com|org)|axo\.dev)$'
forbid "device id" '\b[0-9A-F]{8}-[0-9A-F]{16}\b' ':0{8}-0{16}$'
forbid "credential" \
    '-----BEGIN [A-Z ]*PRIVATE KEY|\b(gh[pousr]_|github_pat_|AKIA|xox[abp]-)[A-Za-z0-9_-]{16,}'

for file in "${files[@]}"; do
    case $file in *.rs) ;; *) continue ;; esac
    lines=$(wc -l < "$file")
    [ "$lines" -le 500 ] || fail "$file has $lines lines, the limit is 500"
    case $file in
    # `lib.rs` declares the one module that may use it.
    */tests/* | crates/runtee-core/src/sys/* | crates/runtee-core/src/lib.rs) ;;
    *) grep -q '^#!\[forbid(unsafe_code)\]$' "$file" || fail "$file must forbid unsafe code" ;;
    esac
done

cmp -s crates/runtee-cli/assets/v1.output.schema.json schemas/v1.output.schema.json ||
    fail "schemas/v1.output.schema.json differs from the schema that runtee prints"

# Real copies, because links do not survive every checkout. The packages need their own.
for crate in crates/*/; do
    for license in LICENSE-MIT LICENSE-APACHE; do
        if [ -L "$crate$license" ] || ! cmp -s "$license" "$crate$license"; then
            fail "$crate$license must be a copy of $license"
        fi
    done
done

[ "$failed" = 0 ] && echo "check-repo: ${#files[@]} files, all good"
exit "$failed"
