#!/usr/bin/env bash
#
# scripts/lib/crash-matrix.sh (RD-191-09): the one nextest run (RD-1560-29), the binaries it builds
# and the trigger crates it derives from scripts/lib/crash-matrix.list, on a scratch tree, then
# the real list against the workspace — every listed crate has a `failpoints` feature, and every
# crate with one is listed or reached through a listed crate's feature, so a new owning crate
# cannot be forgotten — and every test behind the feature in the shared run carries `crash`, so
# its filter cannot miss one (RD-1120-08).
#
# Pure bash, no cargo. check.sh runs it when scripts/ change, and under --full.
#
#   scripts/tests/crash-matrix.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
# shellcheck source=../lib/crash-matrix.sh
source "$ROOT/scripts/lib/crash-matrix.sh"

cd "$SCRATCH"
mkdir -p crates/rd-core crates/rd-a crates/rd-b crates/rd-api crates/rd-api-admin
printf '[features]\nfailpoints = []\n' > crates/rd-core/Cargo.toml
printf '[features]\nfailpoints = ["rd-core/failpoints"]\n' \
    | tee crates/rd-a/Cargo.toml crates/rd-b/Cargo.toml crates/rd-api-admin/Cargo.toml > /dev/null
printf '[features]\nfailpoints = ["rd-api-admin/failpoints"]\n' > crates/rd-api/Cargo.toml
cat > list <<'EOF2'
# a comment
rd-core
rd-a

rd-api   --test admin stopped_updates
rd-b     --test b_crash
EOF2
export RD_CRASH_MATRIX_LIST=list

shared="((package(=rd-core)|package(=rd-a))&($RD_CRASH_MATRIX_FILTER))"
admin="(package(=rd-api)&(binary(=admin))&(test(~stopped_updates)))"
expect "one run: every feature and package, the libraries and the named binaries, each row its tests" \
    "--features rd-core/failpoints,rd-a/failpoints,rd-api/failpoints,rd-b/failpoints -p rd-core -p rd-a -p rd-api -p rd-b --lib --test admin --test b_crash -E $shared|$admin|(package(=rd-b)&(binary(=b_crash)))" \
    "$(rd_crash_matrix_runs)"
expect "named packages: their rows alone" \
    "--features rd-api/failpoints -p rd-api --lib --test admin -E $admin" "$(rd_crash_matrix_runs rd-api)"
expect "owners trigger; a driver's forwarded crate does, the driver does not" \
    "rd-a rd-api-admin rd-b rd-core" "$(rd_crash_matrix_triggers | paste -sd' ' -)"
mkdir -p crates/rd-a/src crates/rd-a/tests
cat > crates/rd-a/src/lib.rs <<'EOF2'
#[cfg(all(test, feature = "failpoints"))]
mod crash_tests;
#[cfg(all(test, feature = "failpoints"))]
mod stops;
#[cfg(not(feature = "failpoints"))]
mod plain;
#[cfg(feature = "failpoints")]
pub fn helper() {}
EOF2
cat > crates/rd-a/src/queue_tests.rs <<'EOF2'
#[cfg(feature = "failpoints")]
#[tokio::test]
async fn a_crash_before_the_write() {}

/// Documented and gated.
#[cfg(feature = "failpoints")]
#[tokio::test]
async fn a_stop_before_the_write() {}
EOF2
printf '#![cfg(feature = "failpoints")]\n' | tee crates/rd-a/tests/b_crash.rs > crates/rd-a/tests/plain.rs
expect "a gated test the filter misses is named, one that carries crash is not" \
    "crates/rd-a/src/lib.rs: stops
crates/rd-a/src/queue_tests.rs: a_stop_before_the_write
crates/rd-a/tests/plain.rs: the whole file" "$(rd_crash_matrix_unfiltered)"

# The binaries the shared filter can reach: a name with crash, a file with crash or failpoint, in
# the binary's root or its own directory; shared test code that carries either word counts for all.
mkdir -p crates/rd-a/tests/suite crates/rd-a/tests/support
printf 'fn quiet() {}\n' | tee crates/rd-a/tests/quiet.rs crates/rd-a/tests/support/mod.rs > crates/rd-a/tests/suite/main.rs
printf 'fn a_crash_case() {}\n' > crates/rd-a/tests/suite/cases.rs
expect "the binaries a crash test can sit in, and no other" "b_crash plain suite" \
    "$(rd_crash_matrix_binaries rd-a | paste -sd' ' -)"
expect "and in the shared run's line" "--lib --test b_crash --test plain --test suite --test admin" \
    "$(rd_crash_matrix_runs | grep -oE -- '--lib( --test [a-z_]+)*' | paste -sd' ' -)"
printf 'fn failpoint_fixture() {}\n' > crates/rd-a/tests/support/mod.rs
expect "shared test code with a crash word: every binary" "b_crash plain quiet suite" \
    "$(rd_crash_matrix_binaries rd-a | paste -sd' ' -)"
expect "a package without tests/: none" "" "$(rd_crash_matrix_binaries rd-b)"

printf 'rd-a --test only\n' > list
expect "no shared run without a package for it" \
    "--features rd-a/failpoints -p rd-a --lib --test only -E (package(=rd-a)&(binary(=only)))" \
    "$(rd_crash_matrix_runs)"
printf 'rd-a one_name\n' > list
expect "a selection without --test: the library's tests" \
    "--features rd-a/failpoints -p rd-a --lib -E (package(=rd-a)&(kind(=lib))&(test(~one_name)))" \
    "$(rd_crash_matrix_runs)"
printf 'rd-a --lib\n' > list
expect "anything else in a selection is refused" "refused" \
    "$(rd_crash_matrix_runs 2> /dev/null || echo refused)"

# CI's run: the same line, on Windows with the package whose features `rust`'s cache was built with.
mkdir -p bin scripts/lib
printf '#!/usr/bin/env bash\necho "$*" >> cargo.calls\n' > bin/cargo
printf '' > scripts/lib/junit-flaky.py
chmod +x bin/cargo
ci_line() {
    rm -f cargo.calls
    PATH="$SCRATCH/bin:$PATH" RUNNER_OS="$1" rd_crash_matrix_ci
    cat cargo.calls
}
printf 'rd-a one_name\n' > list
expect "CI on Linux runs the line as it is" \
    "nextest run -P ci --no-fail-fast $(rd_crash_matrix_runs)" "$(ci_line Linux)"
expect "on Windows rd-capture is selected too" \
    "nextest run -P ci --no-fail-fast $(rd_crash_matrix_runs) -p rd-capture" "$(ci_line Windows)"

# --- the real list ---------------------------------------------------------------------------------

cd "$ROOT"
RD_CRASH_MATRIX_LIST=scripts/lib/crash-matrix.list
missing=""
while read -r package _; do
    [[ -n "$(rd_crash_matrix_feature "$package")" || "$package" == rd-core ]] || missing+=" $package"
done < <(rd_crash_matrix_rows)
expect_true "the list was read" '[[ "$(rd_crash_matrix_rows | wc -l)" -gt 10 ]]'
expect "every listed crate has a failpoints feature" "" "$missing"
reached="$( { rd_crash_matrix_rows | cut -d' ' -f1; rd_crash_matrix_triggers; } | LC_ALL=C sort -u)"
unlisted=""
for manifest in crates/*/Cargo.toml; do
    grep -q '^failpoints *=' "$manifest" || continue
    crate="$(basename "$(dirname "$manifest")")"
    grep -qx "$crate" <<< "$reached" || unlisted+=" $crate"
done
expect "every crate with a failpoints feature is in the matrix" "" "$unlisted"
expect "every test behind failpoints in the shared run is in its filter" "" \
    "$(rd_crash_matrix_unfiltered)"
expect "the real list is one run" "1" "$(rd_crash_matrix_runs | wc -l | tr -d ' ')"
declared=""
while read -r package _; do
    grep -q '^\[\[test\]\]' "crates/$package/Cargo.toml" && declared+=" $package"
done < <(rd_crash_matrix_rows)
expect "no listed crate declares a [[test]] the binaries' rule would not see" "" "$declared"

# rd-capture lends CI's Windows run its features and nothing else (RD-1660-07).
same=""
for test in crates/rd-capture/tests/*; do
    name="$(basename "$test" .rs)"
    [[ " $(rd_crash_matrix_runs) " != *" --test $name "* ]] || same+=" $name"
done
expect_true "rd-capture has no library the run would build" \
    '[[ -f crates/rd-capture/src/main.rs && ! -f crates/rd-capture/src/lib.rs ]] && ! grep -q "^\[lib\]" crates/rd-capture/Cargo.toml'
expect "nor a test binary of a name the run asks for" "" "$same"

# The shipped programs have no crash point (RD-1660-07): in the manifests the feature stands only
# in its own `failpoints = […]` line, never among the defaults or a dependency's features, and
# nothing that builds a package turns it on.
expect "no manifest turns failpoints on" "" \
    "$(grep -nE 'failpoints' Cargo.toml crates/*/Cargo.toml plugins/*/Cargo.toml \
        | grep -vE '^crates/[^:]+:[0-9]+:failpoints = \[("[a-z-]+/failpoints")?\]$' || true)"
expect "nor does a script or workflow that builds a package" "" \
    "$(grep -lE 'failpoints|--all-features' scripts/package-*.sh scripts/lib/package.sh docker/Dockerfile \
        .github/workflows/release*.yml .github/workflows/repro.yml || true)"

finish_tests "crash-matrix"
