#!/usr/bin/env bash
#
# scripts/ci-rust-tests.sh, the test step of ci.yml's `rust` job, against a stub `cargo`: on Linux
# five groups, the rd-api integration binaries named from crates/rd-api/tests/*/main.rs, each
# group's executables deleted once it ran and libraries kept, every group run to its end and the
# script failing at the end; on Windows one `--workspace` group (RD-1120-07); `--no-run` without
# `--no-fail-fast`, which nextest refuses beside it. On a Dependabot pull request, and only there,
# without the two licence list tests of rd-api (RD-1580-12).
#
# Pure bash. check.sh runs it when scripts/ change, and under --full.
#
#   scripts/tests/ci-rust-tests.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

# cargo: logs its arguments one call per line, links one test executable, one library and one
# build script per call in Cargo 1.100's build directory (a unit's out/ beside its fingerprint),
# writes a JUnit report, and fails for the selection named in $FAKE/fail.
export FAKE="$SCRATCH/fake"
mkdir -p "$FAKE" "$SCRATCH/bin"
cat > "$SCRATCH/bin/cargo" <<'EOF'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/cargo.calls"
calls="$(wc -l < "$FAKE/cargo.calls")"
unit() {
    mkdir -p "target/debug/build/$1/out" "target/debug/build/$1/fingerprint"
    touch "target/debug/build/$1/fingerprint/$2"
}
unit "test_$calls/0123" "test-integration-test-test_$calls"
unit "dep_$calls/4567" "lib-dep_$calls"
unit "script_$calls/89ab" "build-script-build-script-build"
mkdir -p target/nextest/ci
sleep 0.01
touch "target/debug/build/test_$calls/0123/out/test_$calls-0123" \
    "target/debug/build/test_$calls/0123/out/test_$calls-0123.pdb" \
    "target/debug/build/dep_$calls/4567/out/libdep_$calls.rlib" \
    "target/debug/build/script_$calls/89ab/out/build_script_build-89ab"
echo "<testsuites/>" > target/nextest/ci/junit.xml
[[ -f "$FAKE/fail" && "$*" == *"$(cat "$FAKE/fail")"* ]] && exit 101
exit 0
EOF
chmod +x "$SCRATCH/bin/cargo"
# Present, so that no run here installs one.
printf '#!/bin/sh\n' > "$SCRATCH/bin/zsh"
chmod +x "$SCRATCH/bin/zsh"
export PATH="$SCRATCH/bin:$PATH"

WORK="$SCRATCH/work"
mkdir -p "$WORK/crates/rd-api/tests/"{access,queue,common}
touch "$WORK/crates/rd-api/tests/access/main.rs" "$WORK/crates/rd-api/tests/queue/main.rs"
export RUNNER_TEMP="$SCRATCH/temp"
# Runs the script on runner OS $1 with the rest as its arguments, from a clean target/.
tests_on() {
    local os="$1"
    shift
    rm -rf "$WORK/target" "$RUNNER_TEMP" "$FAKE/cargo.calls"
    mkdir -p "$RUNNER_TEMP"
    run_status bash -c "cd '$WORK' && RUNNER_OS='$os' '$ROOT/scripts/ci-rust-tests.sh' $*"
}

# --- Linux: the groups ---------------------------------------------------------------------------
tests_on Linux
expect_status "Linux, all green" 0
expect "five groups, the rd-api suites by their directories" \
    "nextest run -P ci --no-fail-fast --workspace --exclude rd-api --exclude rd-plugin-ext --exclude rdownloader|nextest run -P ci --no-fail-fast -p rd-plugin-ext|nextest run -P ci --no-fail-fast -p rdownloader --run-ignored all -E not binary(kill_restart)|nextest run -P ci --no-fail-fast -p rd-api --lib|nextest run -P ci --no-fail-fast -p rd-api --test access --test queue" \
    "$(paste -sd'|' "$FAKE/cargo.calls")"
expect "every group's executables and what is named after them deleted" "" \
    "$(find "$WORK/target/debug/build" -name 'test_*-0123*')"
expect "the libraries kept" "5" "$(find "$WORK/target/debug/build" -name 'libdep_*' | wc -l)"
expect "the build scripts kept" "5" "$(find "$WORK/target/debug/build" -name 'build_script_build-*' | wc -l)"
expect "a JUnit report per group" "5" "$(find "$RUNNER_TEMP/junit" -name 'group-*.xml' | wc -l)"

echo "-p rdownloader" > "$FAKE/fail"
tests_on Linux
expect_status "a failed group fails the script" 1
expect "and every group after it still runs" "5" "$(wc -l < "$FAKE/cargo.calls")"
rm -f "$FAKE/fail"

tests_on Linux --no-run
expect_status "--no-run" 0
expect_true "builds without --no-fail-fast" \
    '! grep -q -- --no-fail-fast "$FAKE/cargo.calls" && [[ $(grep -c -- "-P ci --no-run" "$FAKE/cargo.calls") -eq 5 ]]'

# --- Windows: one group (RD-1120-07) -------------------------------------------------------------
tests_on Windows
expect_status "Windows, green" 0
expect "one --workspace group" "nextest run -P ci --no-fail-fast --workspace" "$(cat "$FAKE/cargo.calls")"
echo "--workspace" > "$FAKE/fail"
tests_on Windows
expect_status "Windows, red: fails" 1
rm -f "$FAKE/fail"
tests_on Windows --no-run
expect "Windows --no-run builds the same one group" "nextest run -P ci --no-run --workspace" "$(cat "$FAKE/cargo.calls")"

# --- Dependabot's pull requests: without the two licence list tests (RD-1580-12) -----------------
LISTS="-E not (package(rd-api) & (test(=about::tests::every_locked_crate_is_listed_or_known_not_to_ship) | test(=about::tests::every_production_npm_package_is_listed)))"
export GITHUB_HEAD_REF=dependabot/cargo/cargo-minor-0123456789
tests_on Linux
expect_status "a Dependabot pull request, green" 0
expect "the list tests leave the group of rd-api's library" \
    "nextest run -P ci --no-fail-fast -p rd-api --lib $LISTS" "$(grep -- '-p rd-api --lib' "$FAKE/cargo.calls")"
expect "and no other group" "1" "$(grep -c 'every_locked_crate' "$FAKE/cargo.calls")"
expect_true "and the log says so" '[[ "$output" == *"::notice::Dependabot branch"* ]]'
tests_on Windows
expect "on Windows they leave the one group" \
    "nextest run -P ci --no-fail-fast --workspace $LISTS" "$(cat "$FAKE/cargo.calls")"
# Not a branch that merely holds the word, not a push (no head ref), not another pull request.
for ref in fix/dependabot/thing feature/x ""; do
    export GITHUB_HEAD_REF="$ref"
    tests_on Linux
    expect_true "every test runs on '${ref:-a push}'" \
        '! grep -q -- "-E not (package" "$FAKE/cargo.calls" && [[ "$output" != *"::notice::"* ]]'
done
unset GITHUB_HEAD_REF
# The filter names tests by their exact names: a renamed test would run again unnoticed.
for name in every_locked_crate_is_listed_or_known_not_to_ship every_production_npm_package_is_listed; do
    expect_true "rd-api's about tests still hold $name" \
        "grep -q 'fn ${name}()' '$ROOT/crates/rd-api/src/about.rs'"
done

tests_on Linux --bogus
expect_status "an unknown argument is refused" 2

# --- the coming release (RD-1740-04) ----------------------------------------------------------------
RD_RELEASE_VERSION='1.4.0; id' tests_on Windows
expect_status "anything but a version is refused" 2
expect_true "before a test is built" '[[ ! -s "$FAKE/cargo.calls" ]]'
RD_RELEASE_VERSION=1.4.0 tests_on Windows
expect_status "a version is taken" 0
RD_RELEASE_VERSION='' tests_on Windows
expect_status "empty is none" 0

finish_tests "ci-rust-tests"
