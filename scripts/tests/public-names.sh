#!/usr/bin/env bash
#
# Two guards over what the public tree names. A foreign source that was read is named: every line of
# scripts/named-sources.txt stands in the head of our file and in NOTICE (RD-1730-02,
# scripts/lib/named-sources.py). A release page is not named outside its allowlist (RD-1480-23,
# scripts/lib/public-names.py). Each runs over this checkout first, then against hand-written cases
# in a scratch repository.
#
# Pure python3, git and bash: it runs in a second.
#
#   scripts/tests/public-names.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
GUARD="$ROOT/scripts/lib/public-names.py"
SOURCES="$ROOT/scripts/lib/named-sources.py"
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT

run_status python3 "$SOURCES" "$ROOT"
expect_status "every source that was read is named in this checkout" 0
[[ "$status" -eq 0 ]] || printf '%s\n' "$output"

# The release pages (RD-1480-23): the list is left out of the public repository, where there is
# nothing to read and the case is skipped.
NAMES="$ROOT/scripts/release-site-names.txt"
if [[ -f "$NAMES" ]]; then
    run_status python3 "$GUARD" "$ROOT" "$ROOT/scripts/public-exclude.txt" \
        "$ROOT/scripts/release-site-names-allow.txt" "$NAMES"
    expect_status "this checkout names no release page outside its allowlist" 0
    [[ "$status" -eq 0 ]] || printf '%s\n' "$output"
    run_status python3 - "$ROOT/scripts/public-exclude.txt" <<'PY'
import sys

entries = open(sys.argv[1], encoding="utf-8").read().splitlines()
wanted = ["scripts/release-site-names.txt", "scripts/release-site-names-allow.txt"]
sys.exit(0 if all(name in entries for name in wanted) else 1)
PY
    expect_status "the list of release pages is left out of the public repository" 0
fi

# The sources: a list, a file and NOTICE, then one thing missing at a time.
NAMED="$SCRATCH/named"
mkdir -p "$NAMED/src"
printf 'src/api.rs | OtherLoader | Host.java | GPL-3.0-or-later\n' > "$SCRATCH/sources.txt"
printf '//! Read: OtherLoader, Host.java (GPL-3.0-or-later).\n' > "$NAMED/src/api.rs"
printf 'OtherLoader: Host.java\n' > "$NAMED/NOTICE"
# sources: runs the guard over the scratch files.
sources() {
    run_status python3 "$SOURCES" "$NAMED" "$SCRATCH/sources.txt"
}
sources
expect_status "a source named in the head and in NOTICE passes" 0
printf '//! Read: OtherLoader.\n' > "$NAMED/src/api.rs"
sources
expect_status "a head without file and licence fails" 1
expect_output "and says what is missing" "src/api.rs: its head does not name Host.java, GPL-3.0-or-later"
{ for _ in {1..40}; do echo '//! Text.'; done; printf '//! OtherLoader, Host.java, GPL-3.0-or-later\n'; } > "$NAMED/src/api.rs"
sources
expect_status "a mention below the head does not count" 1
printf '//! Read: OtherLoader, Host.java (GPL-3.0-or-later).\n' > "$NAMED/src/api.rs"
printf 'Nobody.\n' > "$NAMED/NOTICE"
sources
expect_status "a source NOTICE leaves out fails" 1
expect_output "and is named" "NOTICE: does not name OtherLoader, Host.java"
printf 'OtherLoader: Host.java\n' > "$NAMED/NOTICE"
printf 'src/gone.rs | OtherLoader | Host.java | GPL-3.0-or-later\n' > "$SCRATCH/sources.txt"
sources
expect_status "an entry whose file is gone fails" 1
printf '# Nothing.\n' > "$SCRATCH/sources.txt"
sources
expect_status "an empty list fails instead of passing everything" 1

# The names: an invented one, in a scratch tree.
TREE="$SCRATCH/tree"
mkdir -p "$TREE/docs" "$TREE/src"
git -C "$TREE" init -q
printf 'docs/\n' > "$SCRATCH/exclude.txt"
printf '# Invented.\n\nsome[.-]releases\n' > "$SCRATCH/names.txt"
printf '# Changelog\n\n## [Unreleased]\n\n- Something new.\n\n## [1.0.0] - 2026-01-01\n\n- Some-Releases pages.\n' \
    > "$TREE/CHANGELOG.md"
printf '# Release notes\n\n## 1.0.0\n\n- Pages of some.releases.\n' > "$TREE/RELEASE-NOTES.md"
printf 'format = "some.releases list"\n' > "$TREE/src/format.rs"
printf 'Internal notes on some.releases.\n' > "$TREE/docs/notes.md"
cat > "$SCRATCH/allow.txt" <<'LIST'
# A comment.
CHANGELOG.md | @released | history
RELEASE-NOTES.md | @released | history
src/*.rs | some\.releases list | the format's name
LIST

# guard: runs the guard over the scratch tree, its files staged.
guard() {
    git -C "$TREE" add -A
    run_status python3 "$GUARD" "$TREE" "$SCRATCH/exclude.txt" "$SCRATCH/allow.txt" "$SCRATCH/names.txt"
}

guard
expect_status "listed mentions, released history and an excluded path pass" 0

printf 'let page = "https://some.releases/x";\n' >> "$TREE/src/format.rs"
guard
expect_status "a listed file's other line fails" 1
expect_output "and names file and line" "src/format.rs:2: names some[.-]releases outside the allowlist"
printf 'format = "some.releases list"\n' > "$TREE/src/format.rs"

printf 'let page = "https://releases.example/x";\n' > "$TREE/src/page.rs"
guard
expect_status "an example host passes" 0

printf 'Works with some-releases.\n' > "$TREE/README.md"
guard
expect_status "an unlisted file fails" 1
expect_output "and is named" "README.md:1: names some[.-]releases outside the allowlist"
rm "$TREE/README.md"

sed -i 's/- Something new\./- After some.releases./' "$TREE/CHANGELOG.md"
guard
expect_status "a mention under [Unreleased] fails" 1
expect_output "and is named" "CHANGELOG.md:5: names some[.-]releases outside the allowlist"
sed -i 's/- After some\.releases\./- Something new./' "$TREE/CHANGELOG.md"

printf '# Release notes\n\n## 1.1.0\n\n<!-- draft: finished at the release -->\n\n- As some.releases.\n\n## 1.0.0\n\n- Pages of some.releases.\n' \
    > "$TREE/RELEASE-NOTES.md"
guard
expect_status "a draft section of the release notes fails" 1
expect_output "and is named" "RELEASE-NOTES.md:7: names some[.-]releases outside the allowlist"
sed -i '/<!-- draft/d' "$TREE/RELEASE-NOTES.md"
guard
expect_status "a section CHANGELOG.md does not date fails too" 1
expect_output "and is named" "RELEASE-NOTES.md:6: names some[.-]releases outside the allowlist"
printf '# Release notes\n\n## 1.0.0\n\n- Pages of some.releases.\n' > "$TREE/RELEASE-NOTES.md"

printf 'docs/notes.md | some\.releases | a file the export leaves out\n' >> "$SCRATCH/allow.txt"
guard
expect_status "an entry no mention needs fails" 1
expect_output "and is named" "allow.txt:5: no mention needs this entry any more"
sed -i '$d' "$SCRATCH/allow.txt"

printf 'src/*.rs | some\.releases\n' >> "$SCRATCH/allow.txt"
guard
expect_status "an entry without a reason fails" 1
expect_output "and is named" "allow.txt:5: not '<path> | <expression> | <reason>'"
sed -i '$d' "$SCRATCH/allow.txt"

guard
expect_status "back to the passing tree" 0

printf '# Nothing.\n' > "$SCRATCH/names.txt"
guard
expect_status "an empty names file fails instead of passing everything" 1

finish_tests public-names
