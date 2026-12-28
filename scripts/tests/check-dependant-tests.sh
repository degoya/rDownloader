#!/usr/bin/env bash
#
# The test programs of the reverse dependencies at branch level (RD-1720-01), on a scratch tree
# with cargo a stand-in: which crates scripts/lib/scope.sh picks, and that check.sh's test half
# compiles their programs through clippy, runs none of them, and is red when one does not compile.
#
#   scripts/tests/check-dependant-tests.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
export SCRATCH ROOT

# cargo logs its arguments, and as clippy fails while $SCRATCH/red exists.
mkdir -p "$SCRATCH/bin" "$SCRATCH/tree"
cat > "$SCRATCH/bin/cargo" <<'EOF_CARGO'
#!/usr/bin/env bash
echo "$*" >> "$SCRATCH/calls"
if [[ "$1" == clippy && -f "$SCRATCH/red" ]]; then
    echo "error[E0061]: this function takes 3 arguments but 2 arguments were supplied"
    echo "  --> crates/rd-ftp/tests/transfer.rs:7:5"
    exit 101
fi
EOF_CARGO
chmod +x "$SCRATCH/bin/cargo"
export PATH="$SCRATCH/bin:$PATH"

# crate <name> <dependencies> [<file>...]
crate() {
    local name="$1" dependency
    mkdir -p "crates/$name/src"
    touch "crates/$name/src/lib.rs"
    printf '[package]\nname = "%s"\n\n[dependencies]\n' "$name" > "crates/$name/Cargo.toml"
    for dependency in $2; do echo "$dependency.workspace = true" >> "crates/$name/Cargo.toml"; done
    shift 2
    for file in "$@"; do mkdir -p "$(dirname "crates/$name/$file")"; touch "crates/$name/$file"; done
}
cd "$SCRATCH/tree"
crate rd-http "" tests/ranges.rs
crate rd-ftp rd-http tests/transfer.rs tests/transfer/resume.rs
crate rd-media rd-http tests/suite/main.rs
crate rd-notify rd-http
crate rd-stream rd-http tests/fixtures/helper.rs
crate rd-api rd-http tests/queue/main.rs
crate rd-far rd-ftp tests/far.rs

# --- the selection ------------------------------------------------------------------------------
programs() { printf '%s\n' "$@" | rd_scope_test_program_packages | paste -sd' ' -; }
# shellcheck source=../lib/scope.sh
source "$ROOT/scripts/lib/scope.sh"
expect "a program is a file under tests/ or a directory with a main.rs" "rd-ftp rd-media" "$(programs rd-ftp rd-media)"
expect "no tests/, or only what programs share: nothing" "" "$(programs rd-notify rd-stream)"
expect "never rd-api, whose map decides" "" "$(programs rd-api)"
expect "no crate, nothing" "" "$(programs "")"

# --- the test half of a branch run ----------------------------------------------------------------
# branch <touched crate>...: scope and tests as check.sh runs them, its stages the real ones.
branch() {
    rm -f "$SCRATCH/calls"
    run_status bash -c '
        set -euo pipefail
        CHECK_LOGS="$SCRATCH/logs" RUN_KIND=branch JOBS=3 wide_reason="${WIDE:-}"
        for lib in stages scope check-scope check-tests; do source "$ROOT/scripts/lib/$lib.sh"; done
        rd_stages_init
        run_tests() { cargo nextest run "$@"; }
        packages=("$@")
        rd_check_scope_tests
        rd_check_rust_tests_crates
        rd_stages_report
        rd_stages_exit_if_failed
        echo "==> all requested checks passed"
    ' branch "$@"
}
branch rd-http
expect_status "a change to rd-http: green" 0
expect "its tests, the dependants' library tests, and their programs compiled" \
    "nextest run -p rd-http|nextest run --bins -p rd-ftp --lib -p rd-media -p rd-notify -p rd-stream|clippy -p rd-ftp -p rd-media --test * -j 3 -- -D warnings" \
    "$(paste -sd'|' "$SCRATCH/calls")"
expect_true "no program of a dependant is run" '! grep "^nextest" "$SCRATCH/calls" | grep -q -- "--test"'
expect_output "which the run says" "running the test programs of 2 reverse dependencies"

touch "$SCRATCH/red"
branch rd-http
rm "$SCRATCH/red"
expect_status "a program that no longer compiles: red" 1
expect_true "naming where" 'grep -q "crates/rd-ftp/tests/transfer.rs:7:5" "$SCRATCH/logs/failures"'

branch rd-http rd-ftp
expect_true "a touched crate is linted and tested as such, not again as a dependant" \
    'grep -qx "clippy -p rd-far -p rd-media --test \* -j 3 -- -D warnings" "$SCRATCH/calls"'

branch rd-notify
expect_status "a crate nothing builds on: green" 0
expect "and nothing more is compiled" "nextest run -p rd-notify" "$(paste -sd'|' "$SCRATCH/calls")"

WIDE=--full branch rd-http
expect "a wide run runs them all, so nothing is compiled beside it" "nextest run --workspace --exclude rd-api" \
    "$(paste -sd'|' "$SCRATCH/calls")"

finish_tests check-dependant-tests
