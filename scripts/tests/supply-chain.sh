#!/usr/bin/env bash
#
# scripts/supply-chain.sh (RD-1640-01) with a stand-in for cargo-deny and for scripts/advisories.sh,
# asking nobody: an open advisory is exit 1 and named with number, package and fixed version; a
# database that does not answer is exit 2 and never called a finding; clean is 0; every part runs
# whatever the one before it said. That the switches are GitHub's: scripts/tests/workflow-shape.sh.
#
#   scripts/tests/supply-chain.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export FAKE="$SCRATCH/fake" CARGO_HOME="$SCRATCH/cargo-home"
tree="$SCRATCH/tree"
mkdir -p "$tree/scripts/lib" "$FAKE" "$SCRATCH/bin"
cp "$ROOT/scripts/supply-chain.sh" "$tree/scripts/"
cp "$ROOT/scripts/lib/deny-advisories.py" "$tree/scripts/lib/"
# Each stand-in notes its call, prints $FAKE/<part>.out and ends with $FAKE/<part>.exit.
cat > "$SCRATCH/bin/cargo" <<'EOF_CARGO'
#!/usr/bin/env bash
echo "cargo $*" >> "$FAKE/calls"
case "$*" in
    "deny --version") [[ ! -e "$FAKE/no-deny" ]] && echo "cargo-deny 0.0.0"; exit ;;
    *"check advisories"*) part=advisories ;;
    *) part=tree ;;
esac
cat "$FAKE/$part.out" >&2
exit "$(cat "$FAKE/$part.exit")"
EOF_CARGO
cat > "$tree/scripts/advisories.sh" <<'EOF_OSV'
#!/usr/bin/env bash
echo osv >> "$FAKE/calls"
cat "$FAKE/osv.out"
exit "$(cat "$FAKE/osv.exit")"
EOF_OSV
chmod +x "$SCRATCH/bin/cargo" "$tree/scripts/advisories.sh"

SUMMARY='{"fields":{"advisories":{"errors":0,"helps":0,"notes":0,"warnings":0}},"type":"summary"}'
# part <name> <exit> <output>
part() { echo "$2" > "$FAKE/$1.exit"; printf '%s\n' "$3" > "$FAKE/$1.out"; }
clean() {
    rm -f "$FAKE/calls"
    part tree 0 "bans ok, licenses ok, sources ok"
    part advisories 0 "$SUMMARY"
    part osv 0 "==> 31 Python and 548 npm packages, 0 finding(s), 0 waived"
}
ask() { run_status env PATH="$SCRATCH/bin:$PATH" "$tree/scripts/supply-chain.sh"; }
# diagnostic <id> <crate> <version> <severity> <notes as JSON>
diagnostic() {
    printf '{"type":"diagnostic","fields":{"severity":"%s","code":"vulnerability","message":"a flaw in %s","advisory":{"id":"%s","package":"%s","collection":"crates"},"labels":[{"span":"%s %s registry+x"}],"notes":%s}}\n' \
        "$4" "$2" "$1" "$2" "$2" "$3" "$5"
}

clean
ask
expect_status "all clean" 0
expect_output "said with its moment" "the answer holds for now, not for a later run"
expect "the crates' two parts and the other packages were asked for" 4 "$(wc -l < "$FAKE/calls")"

# --- an open advisory ---------------------------------------------------------------------------

mkdir -p "$CARGO_HOME/advisory-dbs/db/crates/wasmtime" "$CARGO_HOME/advisory-dbs/db/crates/chrono"
printf '```toml\n[advisory]\nid = "RUSTSEC-2026-0999"\n\n[versions]\npatched = ["^45.0.9", ">= 52.0.1"]\n```\n\n# A flaw\n' \
    > "$CARGO_HOME/advisory-dbs/db/crates/wasmtime/RUSTSEC-2026-0999.md"
printf '```toml\n[advisory]\nid = "RUSTSEC-2026-0543"\n\n[versions]\npatched = []\n```\n' \
    > "$CARGO_HOME/advisory-dbs/db/crates/chrono/RUSTSEC-2026-0543.md"
part advisories 1 "$(
    diagnostic RUSTSEC-2026-0999 wasmtime 52.0.0 error \
        '["ID: x","1 dependent has version requirements that preclude updating:","host = 1.0.0","  - wasmtime = \"^52\""]'
    diagnostic RUSTSEC-2026-0543 chrono 0.4.46 error '["Solution: No safe upgrade is available!"]'
    diagnostic RUSTSEC-2026-1000 other 1.0.0 error '["Solution: Upgrade to >=1.0.1 (try `cargo update -p other`)"]'
    diagnostic RUSTSEC-2026-1001 yanked 2.0.0 warning '[]'
    echo "$SUMMARY")"
ask
expect_status "an open advisory" 1
expect_output "number, package, every fixed version and what holds it back" \
    "!! crate wasmtime 52.0.0: RUSTSEC-2026-0999 a flaw in wasmtime; fixed in ^45.0.9 or >= 52.0.1, held back by host = 1.0.0; https://rustsec.org/advisories/RUSTSEC-2026-0999"
expect_output "one without a fix says so" "RUSTSEC-2026-0543 a flaw in chrono; no fixed version;"
expect_output "one the database's copy does not hold: cargo-deny's own words" "Solution: Upgrade to >=1.0.1"
expect_output "a warning is no finding" "-- warning: crate yanked 2.0.0"
expect_output "three are" "3 open advisory finding(s)"
expect "the other packages are asked for all the same" osv "$(tail -1 "$FAKE/calls")"

clean
part osv 1 "!! PyPI lxml 1.0: PYSEC-1 a flaw; fixed in 1.1"
ask
expect_status "an open advisory outside the crates" 1
expect_output "is named" "PyPI lxml 1.0: PYSEC-1"
clean
part tree 2 "bans FAILED, licenses ok, sources ok"
ask
expect_status "a ban, a licence or a source" 1

# --- no answer ----------------------------------------------------------------------------------

clean
part advisories 1 '{"fields":{"level":"ERROR","message":"failed to fetch advisory database https://example.invalid/db"},"type":"log"}'
ask
expect_status "RustSec's database cannot be fetched, which cargo-deny ends like a finding" 2
expect_output "with the reason" "failed to fetch advisory database https://example.invalid/db"
expect_true "no finding is claimed" '! grep -qF "open findings" <<< "$output"'
clean
part advisories 0 ""
ask
expect_status "a green that says nothing is no all-clear" 2
clean
part osv 2 "advisories: no answer, nothing checked"
ask
expect_status "OSV does not answer" 2
clean
part tree 1 "[ERROR] failed to read the manifest"
ask
expect_status "cargo-deny breaks off before it judged anything" 2
part osv 1 "!! PyPI lxml 1.0: PYSEC-1 a flaw; fixed in 1.1"
ask
expect_status "a finding beside a missing answer is a finding" 1
expect_output "and the missing answer is said" "not every question was answered; there may be more"
clean
touch "$FAKE/no-deny"
ask
expect_status "without cargo-deny" 2
expect_output "how to get it" "cargo install --locked cargo-deny"

run_status "$tree/scripts/supply-chain.sh" --no-such-option
expect_status "an unknown option" 2

finish_tests supply-chain
