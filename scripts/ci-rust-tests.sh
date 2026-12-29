#!/usr/bin/env bash
#
# The Rust tests of ci.yml's `rust` job, in groups (RD-120-67), and with --no-run the same build
# for its `warm-cache` job (RD-1100-13), which has to compile exactly what `rust` compiles for the
# cache it saves to be the one `rust` restores. CI only; locally scripts/check.sh runs the tests.
#
# In groups, each group's test executables deleted once it ran. The first run on GitHub
# (2026-09-25) filled the disk under one `--workspace` run: the step log stops at "linking with cc
# failed: exit status 1", and the runner died with "No space left on device" writing its own
# diagnostics. That run kept every test executable of the workspace at once, and each rd-api
# integration binary is ~550 MB (this repository's `debug = "line-tables-only"`, which the test
# profile inherits: 120 MB of code, 250 MB of symbol names, 3 MB of debug info). There were 55 of
# them — ~30 GB; since RD-150-10 the suites are modules of six binaries, one per subject, which
# fit in one group. The heavy crates run each alone. The split follows scripts/check.sh, which
# does it for memory on a workstation.
#
# Every group runs to its end, failing or not, and the script fails at the end: one 45-minute run
# has to show every failure, not the first (RD-120-67 took three runs).
#
# Windows in one group, `--workspace` (RD-1120-07): the groups are for Linux's disk, and Windows
# has room to spare. Its five serial groups took 38 of the leg's 48-54 minutes, each with a build
# of its own (12m53, then 2m19 to 4m18, run 37375763106) — the critical path of every wave.
# RUNNER_OS decides, so `warm-cache` builds on each system exactly what `rust` does there, which
# is what makes its cache the one `rust` restores.
#
# On a Dependabot pull request the two licence list tests of rd-api do not run (RD-1580-12, the
# owner's decision of 2026-12-12): Dependabot changes a lock file and cannot run
# scripts/licenses.sh, so both were red on every such pull request, and its red said nothing.
# The list is brought up when the pull request is taken over privately, where the tests run.
# Only there: GITHUB_HEAD_REF, which GitHub sets for a pull request, names its branch.
#
# RD_RELEASE_VERSION, ci.yml's `release_version` input, is the release a tree is on its way to
# (RD-1740-04); empty is none, and anything but a version is refused before a test is built.
#
#   scripts/ci-rust-tests.sh            # -P ci, JUnit per group into $RUNNER_TEMP/junit
#   scripts/ci-rust-tests.sh --no-run   # build every group's executables, run none
set -euo pipefail

# --no-fail-fast only for a real run: nextest refuses it beside --no-run, and the
# release push's warm-cache job, the one caller with --no-run, failed on v1.10.0 for it.
no_run=()
fail_fast=(--no-fail-fast)
case "${1:-}" in
    --no-run) no_run=(--no-run); fail_fast=() ;;
    "") ;;
    *) echo "usage: scripts/ci-rust-tests.sh [--no-run]" >&2; exit 2 ;;
esac

# shellcheck source=lib/release-tag.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib/release-tag.sh"
if [[ -z "${RD_RELEASE_VERSION:-}" ]]; then
    unset RD_RELEASE_VERSION
elif ! rd_release_version "$RD_RELEASE_VERSION"; then
    echo "release_version is no version (X.Y.Z)" >&2
    exit 2
fi

temp="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
stamp="${temp}/rd-tests.stamp"
# Each group overwrites target/nextest/ci/junit.xml, so every report is copied out.
reports="${temp}/junit"
mkdir -p "${reports}"
group=0
failed=0

# The test and binary executables linked since the stamp. Cargo 1.100's build directory
# (RD-1450-03) keeps each unit in target/debug/build/<package>/<hash>/: its output in out/, its
# fingerprint beside it, named `test-…` for a test and `bin-…` for a binary. In such an out/ no
# extension (or `.exe`) is the executable; libraries, proc macros and metadata all carry one, and
# build scripts (`build-script-…`) and their runs (`run-…`) stay. Until 1.100 all of them lay in
# target/debug/deps, which 1.100 no longer makes: a `find` there failed the script after the
# first group.
new_executables() {
    local unit
    for unit in target/debug/build/*/*/; do
        compgen -G "${unit}fingerprint/test-*" > /dev/null \
            || compgen -G "${unit}fingerprint/bin-*" > /dev/null || continue
        find "${unit}out" -maxdepth 1 -type f -newer "${stamp}" \
            \( ! -name '*.*' -o -name '*.exe' \) -print 2> /dev/null || true
    done
}

# One nextest selection, then the executables it linked go: nothing later needs them.
run_group() {
    echo "::group::nextest ${no_run[*]+${no_run[*]} }$*"
    touch "${stamp}"
    group=$((group + 1))
    cargo nextest run -P ci ${fail_fast[@]+"${fail_fast[@]}"} ${no_run[@]+"${no_run[@]}"} "$@" || failed=1
    if [[ -f target/nextest/ci/junit.xml ]]; then
        mv target/nextest/ci/junit.xml "${reports}/group-${group}.xml"
    fi
    new_executables | while IFS= read -r executable; do
        # With it everything named after it: `.pdb` on Windows, the `.o` that macOS keeps for its
        # debug info, `.dwo`, `.d`.
        stem="${executable%.exe}"
        rm -f "${executable}" "${stem}".*
    done
    df -h . | tail -n 1
    echo "::endgroup::"
}

# The selection of the group rd-api's library tests are in: all of them, but for Dependabot.
lists=()
if [[ "${GITHUB_HEAD_REF:-}" == dependabot/* ]]; then
    lists=(-E 'not (package(rd-api) & (test(=about::tests::every_locked_crate_is_listed_or_known_not_to_ship) | test(=about::tests::every_production_npm_package_is_listed)))')
    echo "::notice::Dependabot branch: the two licence list tests of rd-api are skipped, the list is not regenerated here (scripts/licenses.sh, RD-1580-12)"
fi

if [[ "${RUNNER_OS:-}" == Windows ]]; then
    run_group --workspace ${lists[@]+"${lists[@]}"}
    exit "${failed}"
fi
run_group --workspace --exclude rd-api --exclude rd-plugin-ext --exclude rdownloader
run_group -p rd-plugin-ext
# With the ignored test that has zsh parse the completion script (RD-1480-14); the other ignored
# ones, kill_restart's, are recovery.yml's.
if [[ "${RUNNER_OS:-}" == Linux && ${#no_run[@]} -eq 0 ]] && ! command -v zsh > /dev/null; then
    { sudo apt-get update && sudo apt-get install --yes --no-install-recommends zsh; } > /dev/null || failed=1
fi
run_group -p rdownloader --run-ignored all -E 'not binary(kill_restart)'
run_group -p rd-api --lib ${lists[@]+"${lists[@]}"}
# The rd-api integration binaries, one per crates/rd-api/tests/<subject>/main.rs, in one group:
# six of them keep ~3.5 GB of executables at once.
args=()
for main in crates/rd-api/tests/*/main.rs; do
    args+=(--test "$(basename "$(dirname "${main}")")")
done
run_group -p rd-api "${args[@]}"
exit "${failed}"
