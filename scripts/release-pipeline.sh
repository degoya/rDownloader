#!/usr/bin/env bash
#
# The release chain, run end to end, with evidence that cannot be faked into a green.
#
# scripts/release.sh is the interactive version of this: it stops after packaging and hands the
# judgement parts back. This one goes all the way to the tag, and is the thing /release drives.
# The difference that matters is not automation but proof — every step appends its raw output to
# an evidence log, records how many bytes it produced, and the tag is refused unless *this run's*
# nonce has a passing, non-empty record for every step before it.
#
# Three properties are the whole point:
#
#   * A step's exit status is read from PIPESTATUS[0], never from the tail of a pipe. Output is
#     teed, never grepped: a filter in front of `tee` would let a failing command report success.
#   * Evidence is per-run. The log header carries a nonce, every marker repeats it, and the gate
#     ignores markers from any other run. A log left over from a previous attempt proves nothing.
#   * A step that produced no output is treated as missing evidence, not as a quiet success.
#
# The release is committed and merged first; the local check and the candidate on GitHub then run
# at the same time on that commit, and the tag needs both (RD-1620-21). Every commit of every
# repository is made before anything is pushed; where a person pushes, the chain halts once, exit
# 75, with all commands (scripts/lib/release-refs.sh).
#
# Usage:
#   scripts/release-pipeline.sh 1.0.1                 # everything up to the tag and the public
#                                                     # export; pushes nothing
#   scripts/release-pipeline.sh 1.0.1 --push          # ... with the public CI before the tag, and
#                                                     # publishes main, the branch, the tag and
#                                                     # the public export; the release binaries
#                                                     # are built, checked and smoke-tested on
#                                                     # GitHub (release-candidate.yml, RD-1520-07)
#   scripts/release-pipeline.sh 1.0.1 --push --local  # ... with the packages and the smoke here
#   scripts/release-pipeline.sh 1.0.1 --resume        # continue the run this log already started,
#                                                     # with its --push and --local; after the halt
#                                                     # for the pushes it reads every remote first;
#                                                     # after a change of the tree a step runs
#                                                     # again if it reads what changed (RD-1270-12)
#   scripts/release-pipeline.sh 1.0.1 --plan          # print the steps and exit
#   scripts/release-pipeline.sh 1.8.0-beta.1 --push   # a pre-release (see below)
#
# A pre-release is `X.Y.Z-beta.N`, and nothing else (owner, 2026-09-30). It runs the same steps
# with the same evidence, except three: merge-main is skipped and not required by the gate — the
# tag goes on the release commit on the release branch, and main stays on the last stable
# release; push publishes the release branch and the tag, not main; prepare-public runs only the
# public export, whose main and README then show the beta until the stable release, while the
# public wiki and the website wait for it. The CHANGELOG gets a `## [X.Y.Z-beta.N]` section per
# beta, and docs/roadmap.md names the beta, as docs-gate checks for any release.
#
# There is deliberately no --skip-tests, --no-verify or --force. Every flag this script does not
# have is a green it cannot report falsely.
#
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Sourced before the `cd`, because the lock library resolves this script's own path from $0.
# The lock itself is taken further down, once --plan has had its say.
# shellcheck source=lib/lock.sh
source "$ROOT/scripts/lib/lock.sh"
# shellcheck source=lib/verified.sh
source "$ROOT/scripts/lib/verified.sh"
# shellcheck source=lib/public-ci.sh
source "$ROOT/scripts/lib/public-ci.sh"
# shellcheck source=lib/release-tag.sh
source "$ROOT/scripts/lib/release-tag.sh"
cd "$ROOT"

# Capped for the same reason every other script here caps it (scripts/lib/jobs.sh). Clippy over
# the whole workspace gets 2.
# shellcheck source=lib/jobs.sh
source "$ROOT/scripts/lib/jobs.sh"
RELEASE_BRANCH="${RELEASE_BRANCH:-development}"
MAIN_BRANCH="${MAIN_BRANCH:-main}"

VERSION=""
# 0 nothing is pushed, 1 --push --local (the packages and the smoke here), 2 --push alone: the
# steps of RD_RELEASE_ON_GITHUB are release-candidate.yml's on GitHub (RD-1520-07).
DO_PUSH=0
LOCAL=0
RESUME=0
PLAN_ONLY=0
# The parse below shifts every argument away; the lock re-executes this script with the
# original ones, so they are kept here first.
ORIGINAL_ARGS=("$@")

while [[ $# -gt 0 ]]; do
    case "$1" in
        --push) DO_PUSH=1; shift ;;
        --resume) RESUME=1; shift ;;
        --plan) PLAN_ONLY=1; shift ;;
        --local) LOCAL=1; shift ;;
        -h|--help) sed -n '2,51p' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *) VERSION="$1"; shift ;;
    esac
done

[[ "$DO_PUSH" -eq 0 || "$LOCAL" -eq 1 ]] || DO_PUSH=2
if [[ -z "$VERSION" ]]; then
    echo "usage: scripts/release-pipeline.sh <version> [--push [--local]] [--resume] [--plan]" >&2
    exit 2
fi
if ! rd_release_version "$VERSION"; then
    echo "not a release version: $VERSION (X.Y.Z, or X.Y.Z-beta.N for a pre-release)" >&2
    exit 2
fi
PRERELEASE=0
rd_is_prerelease "$VERSION" && PRERELEASE=1

# artifacts/ is gitignored, which is exactly where the evidence log belongs: it must not be able
# to end up in the release commit it is evidence for.
mkdir -p artifacts
LOG="$ROOT/artifacts/release-evidence-$VERSION.log"

# A --resume without --push goes on as the run was started: forgetting the flag after the halt for
# the pushes would otherwise end the chain without having looked at one remote (RD-1620-21).
if [[ "$RESUME" -eq 1 && "$DO_PUSH" -eq 0 && -f "$LOG" ]]; then
    DO_PUSH="$(sed -nE 's/^##RD-(RELEASE|PUSH) .* push=([012])( .*)?$/\2/p' "$LOG" | tail -1)"
    DO_PUSH="${DO_PUSH:-0}"
    [[ "$DO_PUSH" -ne 2 || "$LOCAL" -eq 0 ]] || DO_PUSH=1
fi

# ---------------------------------------------------------------------------------------------
# The steps, in the order they have to happen.
#
# sign-plugins sits *before* the packaging steps on purpose. The user-facing order says "build,
# then sign", but package-linux.sh and package-windows.sh copy dist/plugins into the package and
# refuse a package short of a plugin, so a signature produced afterwards would never reach the
# artifact. Signing first and verifying the packaged result afterwards keeps both halves honest.
#
# The commit and the merge come before every check that takes long (RD-1620-21): the local check
# (test, clippy, web, sign-plugins) and public-ci then run beside each other on the very commit
# that is tagged (run_release_checks). Until 1.62 the --full ran before the chain and GitHub after
# it, about 30 minutes one behind the other.
#
# archive-jobs sits between docs-gate and commit-guard: the job files the release finished move
# into the jobs archive once their status is written, and are staged with the rest.
#
# push-targets is first (RD-1650-02): scripts/release-push-targets.sh asks every remote whether it is there
# and would take the push, in seconds and without pushing, before anything is built. A remote
# changes without the tree, so a --resume asks again until the tag is made (step_stands).
#
# advisories sits right after preflight and advisories-again right before the local check and the
# candidate (RD-1640-01): scripts/supply-chain.sh, the questions of GitHub's supply-chain job. The
# databases change without the tree, so neither green counts for a later run: a --resume asks again
# until the tag is made (step_stands). Steps of their own, so that a finding ends the chain before
# the lanes start and nothing has reached GitHub.
#
# compat sits right after them (RD-170-08): a break of the REST API or the plugin contract
# that nobody acknowledged is a decision still to take, and it is cheaper to learn that before
# the hours of test and packaging than after them.
#
# doc-facts sits before the commit, whose content it writes; test still carries a --full green of
# the tree before the bump, because documentation beside the version lines does not count
# (rd_prebump_green).
#
# prepare-public commits the public export, the wiki and the website before push publishes
# anything, so a site that does not build is found while nothing is out yet.
#
# build-linux and build-windows are independent — two targets, two output directories, both read
# the web/dist the web step built and the dist/plugins sign-plugins signed — so with a second lane
# (RD_LANES > 1, scripts/lib/lock.sh) they run at once, Windows in a target directory of its own
# (target/lanes/windows). The other steps stay in order: web must finish before either package
# embeds it, sign-plugins before either package copies the plugins, and test and clippy share the
# one debug target the packages do not use. Each keeps its own evidence record (run_steps_parallel).
# Right before them, also on a --resume, rd_release_web_dist rebuilds a web/dist that
# scripts/web-dist-stale.sh calls stale (RD-1130-01).
# ---------------------------------------------------------------------------------------------
STEP_IDS=(
    push-targets preflight advisories compat version-bump doc-facts docs-gate archive-jobs commit-guard commit
    merge-main advisories-again test clippy web sign-plugins public-ci build-linux build-windows verify-artifacts smoke
    evidence-gate tag prepare-public push
)

step_command() {
    case "$1" in
        push-targets)     echo "step_push_targets" ;;
        preflight)        echo "step_preflight" ;;
        advisories|advisories-again) echo "step_advisories" ;;
        compat)           echo "step_compat" ;;
        version-bump)     echo "step_version_bump" ;;
        test)             echo "step_test" ;;
        clippy)           echo "step_clippy" ;;
        web)              echo "step_web" ;;
        sign-plugins)     echo "step_sign_plugins" ;;
        build-linux)      echo "step_build_linux" ;;
        build-windows)    echo "step_build_windows" ;;
        verify-artifacts) echo "step_verify_artifacts" ;;
        smoke)            echo "step_smoke" ;;
        doc-facts)        echo "step_doc_facts" ;;
        docs-gate)        echo "step_docs_gate" ;;
        archive-jobs)     echo "step_archive_jobs" ;;
        commit-guard)     echo "step_commit_guard" ;;
        commit)           echo "step_commit" ;;
        merge-main)       echo "step_merge_main" ;;
        evidence-gate)    echo "step_evidence_gate" ;;
        public-ci)        echo "step_public_ci" ;;
        tag)              echo "step_tag" ;;
        push)             echo "step_push" ;;
        prepare-public)   echo "step_prepare_public" ;;
    esac
}

# The steps that run side by side when there is a second lane; each list is started at its first
# step and the rest of it is skipped by the main loop.
PARALLEL_STEPS=(build-linux build-windows)
# The local check, one after the other in the lane beside public-ci (run_release_checks).
LOCAL_CHECK_STEPS=(test clippy web sign-plugins)
# The steps after the merge: their greens are about the commit that is tagged (step_on_tree).
# shellcheck disable=SC2034  # read by lib/release-evidence.sh and lib/release-steps-publish.sh
RD_TREE_STEPS=(advisories-again "${LOCAL_CHECK_STEPS[@]}" public-ci build-linux build-windows verify-artifacts smoke)

# Everything the evidence gate demands a clean record for: every step before it, the push targets,
# the public CI and the second look at the advisories only where something is pushed.
GATE_REQUIRES=(
    preflight advisories compat version-bump doc-facts docs-gate archive-jobs commit-guard commit
    merge-main test clippy web sign-plugins build-linux build-windows verify-artifacts smoke
)
[[ "$DO_PUSH" -eq 0 ]] || GATE_REQUIRES+=(push-targets advisories-again public-ci)
# A pre-release is never merged into main, so its gate cannot ask for that step's record.
if [[ "$PRERELEASE" -eq 1 ]]; then
    mapfile -t GATE_REQUIRES < <(printf '%s\n' "${GATE_REQUIRES[@]}" | grep -vx merge-main)
fi

# With --push alone (RD-1520-07) these steps are release-candidate.yml's: GitHub builds the Linux
# and Windows release binaries as release.yml does (Windows natively with MSVC, where the local
# step cross-builds with xwin), checks the archives' layout, VERSION.txt and `--version`, and runs
# scripts/release-smoke.sh against the Linux binary. The local packages were never the shipped
# ones: release.yml builds again from the tag. public-ci dispatches the workflow, and the tag
# needs its green for exactly this tree (step_tag). The gate no longer asks for their records.
RD_RELEASE_ON_GITHUB=(build-linux build-windows verify-artifacts smoke)
if [[ "$DO_PUSH" -eq 2 ]]; then
    mapfile -t GATE_REQUIRES < <(printf '%s\n' "${GATE_REQUIRES[@]}" \
        | grep -vxF -f <(printf '%s\n' "${RD_RELEASE_ON_GITHUB[@]}"))
fi
# Whether step $1 is left to release-candidate.yml in this run.
rd_release_on_github() { [[ "$DO_PUSH" -eq 2 && " ${RD_RELEASE_ON_GITHUB[*]} " == *" $1 "* ]]; }

if [[ "$PLAN_ONLY" -eq 1 ]]; then
    echo "release $VERSION$([[ $PRERELEASE -eq 1 ]] && echo " (pre-release)") — $(( ${#STEP_IDS[@]} - 1 )) steps, push $([[ $DO_PUSH -ne 0 ]] && echo enabled || echo disabled)$([[ $DO_PUSH -eq 2 ]] && echo ", packages and smoke on GitHub (--local: here)")"
    lanes="$(rd_lanes)" || exit 2
    for id in "${STEP_IDS[@]}"; do
        [[ "$id" =~ ^(push|push-targets|public-ci|advisories-again)$ && "$DO_PUSH" -eq 0 ]] && { echo "  - $id (skipped: --push not given)"; continue; }
        rd_release_on_github "$id" && { echo "  - $id (skipped: release-candidate.yml on GitHub, in public-ci)"; continue; }
        [[ "$id" == sign-plugins && "$DO_PUSH" -eq 2 ]] && { echo "  - $id (only --list-unbumped: release.yml signs)"; continue; }
        [[ "$id" == public-ci && "$DO_PUSH" -eq 2 ]] && { echo "  - $id (with release-candidate.yml, whose green the tag needs)"; continue; }
        [[ "$id" == merge-main && "$PRERELEASE" -eq 1 ]] && { echo "  - $id (skipped: a pre-release is not merged into $MAIN_BRANCH)"; continue; }
        [[ "$id" == prepare-public && "$PRERELEASE" -eq 1 ]] && { echo "  - $id (the public export only: no wiki, no website)"; continue; }
        [[ "$id" == test && "$DO_PUSH" -ne 0 ]] && { echo "  - $id (this and the local steps below run beside public-ci)"; continue; }
        if [[ "$lanes" -gt 1 && " ${PARALLEL_STEPS[*]} " == *" $id "* ]]; then
            echo "  - $id (in parallel with the other package, RD_LANES=$lanes)"
            continue
        fi
        echo "  - $id"
    done
    echo "evidence: $LOG"
    exit 0
fi

# From here on the run compiles, so it serialises itself against every other heavy script.
# Not while this file is merely sourced for its step functions: re-running it would be the one
# thing RELEASE_PIPELINE_LIB exists to avoid.
[[ -n "${RELEASE_PIPELINE_LIB:-}" ]] || rd_take_lock "${ORIGINAL_ARGS[@]}"

# ---------------------------------------------------------------------------------------------
# Evidence
# ---------------------------------------------------------------------------------------------

# The refs the release publishes, step_push and RD_HALT.
# shellcheck source=lib/release-refs.sh
source "$ROOT/scripts/lib/release-refs.sh"
# The markers and run_step.
# shellcheck source=lib/release-evidence.sh
source "$ROOT/scripts/lib/release-evidence.sh"
# run_steps_parallel and run_release_checks.
# shellcheck source=lib/release-lanes.sh
source "$ROOT/scripts/lib/release-lanes.sh"

# Decided once, after the lock: the Windows package gets a lane of its own when there is one.
LANES="$(rd_lanes)" || exit 2
WINDOWS_LANE="$(rd_target_dir "$ROOT")/lanes/windows"

if [[ "$RESUME" -eq 1 ]]; then
    [[ -f "$LOG" ]] || { echo "--resume, but $LOG does not exist" >&2; exit 1; }
    NONCE="$(sed -n 's/^##RD-RELEASE .*nonce=\([^ ]*\).*/\1/p' "$LOG" | tail -1)"
    logged_version="$(sed -n 's/^##RD-RELEASE version=\([^ ]*\).*/\1/p' "$LOG" | tail -1)"
    [[ -n "$NONCE" ]] || { echo "$LOG has no run header to resume" >&2; exit 1; }
    [[ "$logged_version" == "$VERSION" ]] || {
        echo "$LOG is evidence for $logged_version, not $VERSION" >&2; exit 1; }
    echo "==> resuming run $NONCE from $LOG$([[ "$DO_PUSH" -eq 0 ]] || echo " (--push$([[ "$DO_PUSH" -eq 2 ]] || echo " --local"))")"
    printf '##RD-PUSH nonce=%s push=%s\n' "$NONCE" "$DO_PUSH" >> "$LOG"
else
    NONCE="$(date +%s)-$$-$RANDOM"
    : > "$LOG"
    printf '##RD-RELEASE version=%s nonce=%s head=%s branch=%s started=%s host=%s push=%s\n' \
        "$VERSION" "$NONCE" "$(git rev-parse HEAD)" "$(git rev-parse --abbrev-ref HEAD)" \
        "$(date -Is)" "$(hostname)" "$DO_PUSH" >> "$LOG"
fi
# The state before the version bump, for the greens carried across it (rd_prebump_green); check.sh
# reads it as well.
RD_PREBUMP_BASE="$(sed -n 's/^##RD-RELEASE .* head=\([^ ]*\).*/\1/p' "$LOG" | tail -1)"
export RD_PREBUMP_BASE

# ---------------------------------------------------------------------------------------------
# Steps
# ---------------------------------------------------------------------------------------------

# shellcheck source=lib/release-steps-build.sh
source "$ROOT/scripts/lib/release-steps-build.sh"
# shellcheck source=lib/release-steps-publish.sh
source "$ROOT/scripts/lib/release-steps-publish.sh"

# ---------------------------------------------------------------------------------------------

# Sourcing this file with RELEASE_PIPELINE_LIB=1 defines the steps and the evidence machinery
# without running a release, so the gate and the commit guard can be tested for what they refuse
# rather than only for what they allow. Nothing else reads this variable.
if [[ -n "${RELEASE_PIPELINE_LIB:-}" ]]; then
    return 0 2> /dev/null || exit 0
fi

# A green step stands on a --resume while the tree is the one the run left (PIPE-09), or while what
# changed since its own tree is nothing it reads (RD-1270-12, resume_tree_check).
[[ "$RESUME" -eq 0 ]] || resume_tree_check | tee -a "$LOG"

for id in "${STEP_IDS[@]}"; do
    # From the version bump on, the packages are the release: VERSION.txt then names it and the
    # commit it was built on instead of `<commit>-dirty` (scripts/lib/version-file.sh). Set here
    # rather than inside the step, which runs in a pipe's subshell and is skipped on --resume.
    [[ "$id" == "version-bump" ]] && export RD_RELEASE_VERSION="$VERSION"
    if [[ "$id" == "public-ci" && "$DO_PUSH" -eq 0 ]]; then
        echo
        echo "==> [public-ci] not requested — the candidate is tagged without the public CI."
        continue
    fi
    if [[ "$id" == "push-targets" && "$DO_PUSH" -eq 0 ]]; then
        echo
        echo "==> [push-targets] not requested — this run pushes nothing."
        continue
    fi
    if [[ "$id" == "advisories-again" && "$DO_PUSH" -eq 0 ]]; then
        echo
        echo "==> [advisories-again] not requested — there is no candidate to ask before."
        continue
    fi
    if [[ "$id" == "push" && "$DO_PUSH" -eq 0 ]]; then
        echo
        echo "==> [push] not requested — nothing is pushed."
        echo "    To publish, in this order:"
        rd_refs_load && rd_refs_commands "${RD_REFS[@]}"
        continue
    fi
    # The local check and the candidate on GitHub, both on the merged commit (RD-1620-21).
    if [[ "$DO_PUSH" -ne 0 && " ${LOCAL_CHECK_STEPS[*]} public-ci " == *" $id "* ]]; then
        [[ "$id" != "${LOCAL_CHECK_STEPS[0]}" ]] || run_release_checks
        continue
    fi
    if [[ "$id" == "merge-main" && "$PRERELEASE" -eq 1 ]]; then
        echo
        echo "==> [merge-main] a pre-release is not merged into $MAIN_BRANCH; the tag goes on $RELEASE_BRANCH."
        continue
    fi
    if rd_release_on_github "$id"; then
        echo
        echo "==> [$id] skipped: release-candidate.yml does it on GitHub in public-ci (--local: here)"
        continue
    fi
    # Before either package embeds web/dist, also on a --resume (rd_release_web_dist, RD-1130-01).
    if [[ "$id" == build-linux ]] && ! rd_release_web_dist 2>&1 | tee -a "$LOG"; then
        echo "!! web/dist could not be made current for the packages — the pipeline stops here." >&2
        echo "   fix it, then: scripts/release-pipeline.sh $VERSION --resume" >&2
        exit 1
    fi
    if [[ "$LANES" -gt 1 && " ${PARALLEL_STEPS[*]} " == *" $id "* ]]; then
        [[ "$id" == "${PARALLEL_STEPS[0]}" ]] && run_steps_parallel "${PARALLEL_STEPS[@]}"
        continue
    fi
    if [[ "$id" == "merge-main" ]]; then
        trap return_to_release_branch EXIT
        if [[ "$RESUME" -eq 1 ]] && step_is_green merge-main \
            && [[ "$(git rev-parse --abbrev-ref HEAD)" != "$MAIN_BRANCH" ]]; then
            echo "==> merge-main is green in this run; back onto $MAIN_BRANCH for the steps after it"
            git checkout -q "$MAIN_BRANCH"
        fi
    fi
    run_step "$id" "$(step_command "$id")"
done

echo
echo "==> $VERSION released$([[ $DO_PUSH -ne 0 ]] && echo " and pushed" || echo ", not pushed")"
echo "    evidence: $LOG"
