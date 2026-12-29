#!/usr/bin/env bash
#
# Integrates a wave (RD-140-22): one integration branch, every wave branch merged into it, and
# the one check of the merged tree — the sequence the `wave` skill describes, as a script
# instead of from memory.
#
#   1. The integration branch and its worktree (scripts/worktree.sh new), from --base.
#   2. Each branch merged with --no-ff. After every merge: duplicate migration numbers and
#      plugin ids, which two branches can each get right and still get wrong together. A
#      conflict only in generated files takes our side; any other conflict stops the run. The
#      merge drivers of .gitattributes are registered first (RD-1100-13): CHANGELOG.md by
#      section, new entries under [Unreleased] across a release too (RD-1220-01), the migration
#      pins as their sorted union, the locale catalogues key by key, the job indexes with
#      conflicts of table rows from both sides (scripts/lib/merge-drivers/).
#   3. The preflight (RD-1110-15): scripts/check.sh --preflight, every check that compiles
#      nothing — script tests, lints, formatting, the test maps, the secret scan — into
#      preflight.log, minutes, each finding collected. Red stops the run with all of them in
#      failures, before the gate's compile. Then the gate (RD-1100-13): scripts/check.sh --gate,
#      clippy over the whole workspace for Linux and for Windows, both with --keep-going, into
#      gate.log. Red stops the run before anything is generated, with every error of both
#      platforms in failures — the generators compile too, and the first compile error used to
#      end the run in one of them.
#   4. The generators once, after the last merge (api-contract, mcp-coverage, web-declarations,
#      licenses when a lock file changed, and archive-jobs, which archives finished jobs and recounts the job
#      index), committed as one chore(generated) commit.
#   5. Components: stale or missing ones are built with --components-only, then a plugin
#      changed under its old version stops the run (it goes back to its branch). After the
#      build, not before (RD-1430-10): a merge that changes components only through Cargo.lock
#      leaves the previous components in place, and asking those let 60 changed plugins through.
#   6. scripts/check.sh --windows, then scripts/check.sh --full — the minute first, the hour only
#      after it is green — detached, so an editor crash does not kill them, with their logs, a
#      PID file, a status file and the failure list under /tmp/claude-<uid>/<integration-branch>/.
#      Each ends at once when its green already covers the merged content up to documentation
#      (RD-160-06), so a run again after a documentation fix costs nothing; --full lists every
#      failing test of the run, not the first (scripts/lib/stages.sh).
#   7. After both are green, scripts/prune-target.sh --if-free: the old crate variants go while
#      the wave's own are the newest, and only when no build holds the target's lock (RD-160-06).
#
# With --public-ci (RD-1120-06, audit P4) step 6 also starts scripts/public-ci.sh <integration>
# --platforms windows --release-workflows, detached beside --windows and --full instead of after
# them: the gate is green and the generators' commit is the content --full checks, so GitHub's
# hour runs in parallel with the local one. Beside ci.yml it runs the release workflows — e2e,
# recovery, self-update, installers — and records their greens per file and tree, so the release
# candidate, the same content plus documentation and a version bump, finds them on record and its
# `public-ci` step starts only what is left (RD-1270-10). Linux is not run on GitHub a second time
# (RD-1280-14; owner, 2026-10-13: "Linux nur auf GitHub beim Release-Kandidaten"): after --full
# the run derives the platforms still due from the recorded green (rd_integrate_ci_platforms) —
# `windows` when the Rust half's local green covers the tree, and nothing more is started;
# `linux,windows` without one, and scripts/public-ci.sh then runs Linux, Windows being on record
# — and names the list in public-ci.log. A red Windows run starts no Linux one; it holds the merge
# already. The release candidate runs Linux on GitHub. Its log is public-ci.log, ending on
# "REAL EXIT", its exit the status file's public-ci=.
#
# run.sh in the log directory is this script's (step 6): one it did not write — a wrapper of the
# coordinator's — is moved aside with a warning instead of being overwritten (RD-1270-17), and its
# own is replaced by a rename, never rewritten in place, so a run still reading it is not disturbed.
#
# Usage:
#   scripts/integrate.sh integration/1.4-w4 feat/a fix/b tooling/c
#   scripts/integrate.sh integration/1.4-w4 feat/a --base integration/1.4-w3
#   scripts/integrate.sh integration/1.4-w4 feat/a --merge-only    # steps 1 and 2
#   scripts/integrate.sh integration/1.4-w4 feat/a --no-check      # steps 1 to 5
#   scripts/integrate.sh integration/1.4-w4 feat/a --no-gate       # step 3 without the gate
#   scripts/integrate.sh integration/1.4-w4 feat/a --no-windows    # no Windows clippy in 6
#   scripts/integrate.sh integration/1.4-w4 feat/a --public-ci     # GitHub beside --full in 6
#
# RD_INTEGRATE_LOGS names another log directory (the tests use it).
#
# Run it again after resolving a conflict or after a fix on a branch: branches already merged are
# skipped, and so is everything that has nothing to do. An integration branch gets no
# branch-level check round of its own — after a fix, this is the round. What it does not do: push,
# or merge into development. Without --public-ci it does not run the public CI either — that is
# then scripts/public-ci.sh <integration-branch> --platforms windows --release-workflows once the
# check is green (linux,windows when no green covers the Rust half, RD-1280-14);
# its green is what lets the wave into development either way.
#
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=lib/integrate.sh
source "$ROOT/scripts/lib/integrate.sh"
# The main checkout, also when this runs from a worktree: the integration worktree goes beside it.
common="$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)"
MAIN="$(dirname "$common")"

usage() {
    echo "usage: scripts/integrate.sh <integration-branch> <branch>... [--base <ref>]" >&2
    echo "       [--merge-only | --no-check] [--no-gate] [--no-windows] [--public-ci]" >&2
    exit 2
}

base="development"
stop_after="check"
gate=1
windows=1
public_ci=0
integration=""
branches=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --base) base="${2:?--base needs a ref}"; shift 2 ;;
        --merge-only) stop_after="merge"; shift ;;
        --no-check) stop_after="components"; shift ;;
        --no-gate) gate=0; shift ;;
        --no-windows) windows=0; shift ;;
        --public-ci) public_ci=1; shift ;;
        -h|--help) sed -n '2,73p' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; usage ;;
        *) if [[ -z "$integration" ]]; then integration="$1"; else branches+=("$1"); fi; shift ;;
    esac
done
[[ -n "$integration" && ${#branches[@]} -gt 0 ]] || usage
for branch in "$base" "${branches[@]}"; do
    git -C "$MAIN" rev-parse --verify --quiet "$branch^{commit}" > /dev/null \
        || { echo "no such branch: $branch" >&2; exit 2; }
done

tree="$MAIN-${integration//\//-}"
logs="${RD_INTEGRATE_LOGS:-/tmp/claude-$(id -u)/${integration//\//-}}"

# --- 1. the integration branch ---------------------------------------------------------------
echo "==> $integration in $tree"
if [[ -d "$tree" ]]; then
    [[ "$(git -C "$tree" branch --show-current)" == "$integration" ]] \
        || { echo "$tree is not on $integration" >&2; exit 1; }
    if git -C "$tree" rev-parse --verify --quiet MERGE_HEAD > /dev/null; then
        echo "a merge is in progress in $tree: resolve it and 'git commit --no-edit' first" >&2
        exit 1
    fi
    if [[ -n "$(git -C "$tree" status --porcelain --untracked-files=no)" ]]; then
        echo "$tree has uncommitted changes" >&2
        git -C "$tree" status --short >&2
        exit 1
    fi
    echo "    exists; continuing"
elif git -C "$MAIN" rev-parse --verify --quiet "refs/heads/$integration" > /dev/null; then
    echo "$integration exists but has no worktree at $tree" >&2
    exit 1
else
    BASE="$base" "$MAIN/scripts/worktree.sh" new "$integration" > /dev/null
    echo "    created from $base"
fi

# --- 2. the merges ---------------------------------------------------------------------------
rd_integrate_merge_drivers "$tree" "$ROOT"
echo "==> merging ${#branches[@]} branch(es)"
for branch in "${branches[@]}"; do
    rd_integrate_merge "$tree" "$branch" || exit 1
    duplicates=0
    problems="$(rd_integrate_duplicates "$tree")" || duplicates=$?
    if [[ "$duplicates" -ne 0 ]]; then
        echo "!! after merging $branch:" >&2
        printf '     %s\n' "$problems" >&2
        if [[ "$duplicates" -eq 2 ]]; then
            echo "   The duplicate check could not read the tree; nothing is known about duplicates." >&2
        else
            echo "   The merge is committed. Renumber on the branch that took the number second, then" >&2
            echo "   'git -C $tree reset --hard HEAD^' and run this again." >&2
        fi
        exit 1
    fi
done
echo "    no duplicate migration number, no duplicate plugin id"
[[ "$stop_after" != merge ]] || { echo "==> --merge-only: stopped after the merges"; exit 0; }

cd "$tree"
mkdir -p "$logs"

# --- 3. the preflight and the gate ------------------------------------------------------------
# Both in the foreground: the preflight takes minutes and compiles nothing, the gate compiles what
# the generators after it would compile anyway. check.sh takes the lock itself for the gate and
# skips a half its green already covers. The preflight leaves the job layout to archive-jobs.sh
# below, which rewrites what --check would refuse.
echo "==> the preflight: what compiles nothing, every finding at once ($logs/preflight.log)"
rd_integrate_check "$logs" preflight env RD_SKIP_JOB_LAYOUT=1 scripts/check.sh --preflight || exit 1
if [[ "$gate" -eq 1 ]]; then
    echo "==> the gate: clippy over the workspace for Linux and Windows, --keep-going ($logs/gate.log)"
    rd_integrate_check "$logs" gate scripts/check.sh --gate || exit 1
else
    echo "==> --no-gate: no lint before the generators"
fi

# --- 4. the generators, once -----------------------------------------------------------------
# Everything they write is committed in one commit: the generated files, and the job files
# archive-jobs.sh moved, the links it rewrote and the index it recounted (RD-1100-13; the job
# index conflicted nine times in the 1.9.1 integration). The tree was clean after the merges, so
# what is modified now is theirs.
echo "==> the generators"
scripts/api-contract.sh
scripts/mcp-coverage.sh
scripts/web-declarations.sh
if ! git diff --quiet "$base" HEAD -- Cargo.lock web/pnpm-lock.yaml rust-toolchain.toml \
    crates/rd-api/licenses scripts/licenses.sh scripts/lib/third_party_notices.py; then
    scripts/licenses.sh
else
    echo "    licences: nothing they come from differs from $base"
fi
scripts/archive-jobs.sh
if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
    git add -u
    git diff --cached --stat | sed 's/^/    /'
    git commit --quiet -m "chore(generated): regenerate after merging $(printf '%s ' "${branches[@]}" | sed 's/ $//')"
    echo "    committed $(git rev-parse --short HEAD)"
else
    echo "    nothing to commit"
fi

# --- 5. components ---------------------------------------------------------------------------
echo "==> plugin components"
# Direct cargo calls in this worktree look for components under its own target/ unless
# CARGO_TARGET_DIR says otherwise; the scripts point there by themselves.
if [[ "$tree" != "$MAIN" && ! -e target/wasm32-unknown-unknown && -d "$MAIN/target/wasm32-unknown-unknown" ]]; then
    mkdir -p target
    ln -s "$MAIN/target/wasm32-unknown-unknown" target/wasm32-unknown-unknown
    echo "    linked target/wasm32-unknown-unknown to the main checkout's"
fi
build="$( (scripts/build-plugins.sh --list-missing; scripts/build-plugins.sh --list-stale) | sort -u)"
if [[ -n "$build" ]]; then
    mapfile -t names <<< "$build"
    echo "    building ${#names[@]}: ${names[*]}"
    scripts/build-plugins.sh --components-only "${names[@]}"
else
    echo "    every component is current"
fi
# Only now (RD-1430-10): --list-unbumped compares the components that exist with the signed
# package of their version, and before the build those are the previous state's. In 1.43-w2 a
# lock-file update changed 60 components, the question before the build found none, and --windows,
# --full and public-ci.sh started on them. Asked once, here: for components that were current the
# build above built nothing, so a question before it would only save a build that is a no-op.
unbumped="$(scripts/build-plugins.sh --list-unbumped)" || exit 1
if [[ -n "$unbumped" ]]; then
    echo "!! these plugins changed under a version already signed — raise it on their branch:" >&2
    while read -r name version member package; do
        echo "     $name $version — $member differs from $package" >&2
    done <<< "$unbumped"
    echo "   On the branch that changed them (for a lock-file update, the one owning Cargo.lock)," >&2
    echo "   with its components built, scripts/plugin-bump.sh --cascade raises exactly these;" >&2
    echo "   then run this again, which merges the raise. The detached check has not started." >&2
    exit 1
fi
echo "    no plugin changed under a version already signed"
[[ "$stop_after" != components ]] || { echo "==> --no-check: stopped before the check"; exit 0; }

# --- 6. the check, detached ------------------------------------------------------------------
# The Windows lint first (RD-1100-13): a minute warm, and red there holds back the hour of --full.
rm -f "$logs/status"
run_marker="# written by scripts/integrate.sh; it replaces this file on every run"
if [[ -f "$logs/run.sh" ]] && [[ "$(sed -n 2p "$logs/run.sh")" != "$run_marker" ]]; then
    foreign="$logs/run.sh.foreign-$(date +%Y%m%d-%H%M%S)"
    mv "$logs/run.sh" "$foreign"
    echo "!! $logs/run.sh was not written by integrate.sh; moved to $foreign" >&2
    echo "   run.sh in this directory is integrate.sh's: keep wrappers in a directory of their own" >&2
fi
{
    echo '#!/usr/bin/env bash'
    echo "$run_marker"
    echo "cd '$tree'"
    echo "export RD_CHECK_LOGS='$logs'"
    # GitHub's Windows first, detached within the run, so its hour overlaps the local one
    # (--public-ci); Linux only after --full, without its green (RD-1280-14, below).
    if [[ "$public_ci" -eq 1 ]]; then
        echo "scripts/public-ci.sh '$integration' --platforms windows --release-workflows > '$logs/public-ci.log' 2>&1 &"
        echo "public_ci_pid=\$!"
    fi
    if [[ "$windows" -eq 1 ]]; then
        echo "scripts/check.sh --windows > '$logs/windows.log' 2>&1; windows=\$?"
        echo "echo \"REAL EXIT: \$windows\" >> '$logs/windows.log'"
    else
        echo "windows=skipped"
    fi
    echo "full=skipped"
    echo "if [[ \$windows == 0 || \$windows == skipped ]]; then"
    echo "    scripts/check.sh --full > '$logs/check.log' 2>&1; full=\$?"
    echo "    echo \"REAL EXIT: \$full\" >> '$logs/check.log'"
    echo "fi"
    echo "prune=skipped"
    echo "if [[ \$full == 0 && ( \$windows == 0 || \$windows == skipped ) ]]; then"
    echo "    scripts/prune-target.sh --if-free > '$logs/prune.log' 2>&1; prune=\$?"
    echo "fi"
    if [[ "$public_ci" -eq 1 ]]; then
        echo "wait \$public_ci_pid; public_ci=\$?"
        echo "if [[ \$public_ci == 0 ]]; then"
        echo "    source scripts/lib/integrate.sh"
        echo "    ci_platforms=\"\$(rd_integrate_ci_platforms '$tree')\""
        echo "    if [[ \$ci_platforms == windows ]]; then"
        echo "        echo \"==> platforms derived from the recorded green: windows — the local Rust green covers this tree; Linux runs on GitHub with the release candidate (RD-1280-14)\" >> '$logs/public-ci.log'"
        echo "    else"
        echo "        echo \"==> platforms derived from the recorded green: \$ci_platforms — no local Rust green covers this tree (RD-1280-14)\" >> '$logs/public-ci.log'"
        echo "        scripts/public-ci.sh '$integration' --platforms \"\$ci_platforms\" >> '$logs/public-ci.log' 2>&1; public_ci=\$?"
        echo "    fi"
        echo "fi"
        echo "echo \"REAL EXIT: \$public_ci\" >> '$logs/public-ci.log'"
    else
        echo "public_ci=skipped"
    fi
    echo "echo \"full=\$full windows=\$windows prune=\$prune public-ci=\$public_ci\" > '$logs/status'"
} > "$logs/run.sh.new"
chmod +x "$logs/run.sh.new"
# A rename, not a rewrite: bash reads a script as it runs, and a run of the last round may still be.
mv -f "$logs/run.sh.new" "$logs/run.sh"
setsid nohup "$logs/run.sh" > /dev/null 2>&1 < /dev/null &
echo "$!" > "$logs/check.pid"
cat <<INFO
==> started, detached: $([[ "$windows" -eq 1 ]] && echo "scripts/check.sh --windows, then --full (only after a green)" || echo "scripts/check.sh --full")$([[ "$public_ci" -eq 1 ]] && echo ", and beside them scripts/public-ci.sh $integration --platforms windows --release-workflows; Linux on GitHub after --full only without its green")
    PID      $(cat "$logs/check.pid") (in $logs/check.pid)
    logs     $([[ "$windows" -eq 1 ]] && echo "$logs/windows.log and check.log" || echo "$logs/check.log")$([[ "$public_ci" -eq 1 ]] && echo ", public-ci.log")
    failures $logs/failures — every failed stage with its failing tests, written as they fail
    status   $logs/status — written last, as "full=<exit|skipped> windows=<exit|skipped> prune=<exit|skipped> public-ci=<exit|skipped>"
             (the prune, into prune.log, only after both are green and when no build holds the lock)
    follow   scripts/watch-run.sh $(cat "$logs/check.pid") $logs/check.log — stage starts, failures, the end

    Judge each log by its closing line "==> all requested checks passed", not by an exit code
    alone. $([[ "$public_ci" -eq 1 ]] && echo "GitHub's verdict is public-ci.log's last lines, the derived platforms among them; red holds the merge." || echo "Then, after a green --full: scripts/public-ci.sh $integration --platforms windows --release-workflows (linux,windows without one)")
INFO
