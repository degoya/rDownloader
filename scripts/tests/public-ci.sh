#!/usr/bin/env bash
#
# scripts/public-ci.sh and scripts/lib/public-ci.sh against stubs (RD-140-22): `gh` is a script
# that answers from files, the export a script that commits into a scratch clone whose origin is
# a bare repository. What is tested is the flow — the platforms become ci.yml's JSON input, a
# dispatched run is watched by its event and its push run skipped, green deletes the public
# branch, and so do red, a run that never appears and one past the ceiling, which fail; a long
# run is waited for past the start deadline — by its id once seen, through an empty list and a
# failed look, its completion read twice (RD-1120-06); a green is recorded per platform, and a platform
# already green for the tree is not dispatched again (RD-160-06), and with Linux and Windows green
# ci.yml's once-per-run jobs neither (RD-1120-07); a job that fails is reported
# the moment it is seen and what did not change is not printed again (RD-1100-13); with
# --release-workflows the release workflows are dispatched beside ci.yml, each only while no green
# covers it, and recorded under their file names, and a red job or run ends the wait at once,
# naming it, while the other runs go on (RD-1270-10); runs an earlier attempt left on the same
# commit are not waited for (RD-1550-01); the release workflows follow ci.yml once its `rust` jobs
# have runners, or at the limit (RD-1560-30) — not GitHub.
#
#   scripts/tests/public-ci.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
export RD_PUBLIC_DIR="$SCRATCH/public"
export RD_PUBLIC_REPO="owner/repo"
export RD_PUBLIC_CI_POLL=0
export RD_PUBLIC_CI_TIMEOUT=30
# The release workflows follow ci.yml at once but in the cases of rd_public_ci_head_start's own.
export RD_PUBLIC_CI_HEAD_START=0
export FAKE="$SCRATCH/fake"
mkdir -p "$FAKE" "$SCRATCH/bin"

# gh: every call is logged; `run list` prints $FAKE/runs, and fails while it does not exist.
# A $FAKE/runs.next replaces $FAKE/runs after one look, so a run can finish while it is watched.
# With RD_PUBLIC_CI_CLOCK set every `run list` moves that clock one second on: a deadline passes
# after a counted number of looks, not after the machine's wall clock (RD-1300-02).
# Lines as the --jq of scripts/lib/public-ci.sh prints them: `<id> <status> <conclusion|-> <url>
# <name>`. `run view <id> --json jobs` prints the jobs in $FAKE/jobs-<id>, in the same shape
# without the id, and a $FAKE/jobs-<id>.next replaces it after one look; `run view <id>` otherwise answers with the first line of $FAKE/view-<id> and
# drops it (`FAIL` fails, `EMPTY` prints nothing), and without one with the run's line in
# $FAKE/runs, failing when there is none.
cat > "$SCRATCH/bin/gh" <<'EOF'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/gh.calls"
case "$1 $2" in
    "auth status") exit 0 ;;
    "workflow run") exit 0 ;;
    # The ids of the runs already on a branch at a commit (RD-1550-01), from $FAKE/earlier.
    "api repos/owner/repo/actions/runs?"*"head_sha="*) cat "$FAKE/earlier" 2> /dev/null || true ;;
    # The finished green runs on a branch, `<id> <path> <head sha>`, from $FAKE/api-runs.
    "api repos/owner/repo/actions/runs"*) cat "$FAKE/api-runs" 2> /dev/null || true ;;
    "api "*) exit 1 ;;
    "run list")
        [[ -z "${RD_PUBLIC_CI_CLOCK:-}" ]] \
            || echo $(( $(cat "$RD_PUBLIC_CI_CLOCK") + 1 )) > "$RD_PUBLIC_CI_CLOCK"
        [[ -f "$FAKE/runs" ]] || exit 1
        cat "$FAKE/runs"
        [[ ! -f "$FAKE/runs.next" ]] || mv "$FAKE/runs.next" "$FAKE/runs"
        ;;
    "run view")
        if [[ "$*" == *"--json jobs"* ]]; then
            cat "$FAKE/jobs-$3" 2> /dev/null || true
            [[ ! -f "$FAKE/jobs-$3.next" ]] || mv "$FAKE/jobs-$3.next" "$FAKE/jobs-$3"
            exit 0
        fi
        if [[ -s "$FAKE/view-$3" ]]; then
            line="$(head -n 1 "$FAKE/view-$3")"
            sed -i 1d "$FAKE/view-$3"
            case "$line" in FAIL) exit 1 ;; EMPTY) exit 0 ;; *) echo "$line" ;; esac
        else
            grep "^$3 " "$FAKE/runs" 2> /dev/null || exit 1
        fi
        ;;
    *) echo "fake gh: unexpected $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$SCRATCH/bin/gh"
export PATH="$SCRATCH/bin:$PATH"

# The repository under test: public-ci.sh and its library, a stub export, one branch.
TREE="$SCRATCH/tree"
mkdir -p "$TREE/scripts/lib"
cp "$ROOT/scripts/public-ci.sh" "$TREE/scripts/"
cp "$ROOT/scripts/lib/"{public-ci,public-ci-rerun,public-ci-version,release-tag,verified,verified-ci,lanes,workspace-version,inert-paths}.sh "$TREE/scripts/lib/"
cat > "$TREE/scripts/export-public.sh" <<'EOF'
#!/usr/bin/env bash
# Stub: records its arguments, commits onto --branch in the public clone and pushes it.
set -euo pipefail
echo "$*" > "$FAKE/export.args"
branch="$(sed -n 's/.*--branch \([^ ]*\).*/\1/p' <<< "$*")"
git -C "$RD_PUBLIC_DIR" checkout -q -B "$branch"
git -C "$RD_PUBLIC_DIR" commit -q --allow-empty -m "export"
git -C "$RD_PUBLIC_DIR" push -q --force origin "$branch"
git -C "$RD_PUBLIC_DIR" checkout -q main
EOF
chmod +x "$TREE/scripts/export-public.sh"
printf '[workspace.package]\nversion = "1.4.0-dev"\n' > "$TREE/Cargo.toml"
git init -q -b development "$TREE"
git -C "$TREE" add -A
git -C "$TREE" commit -qm base
git -C "$TREE" branch integration/1.4-w4

git init -q --bare -b main "$SCRATCH/public.git"
git clone -q "$SCRATCH/public.git" "$RD_PUBLIC_DIR" 2> /dev/null
git -C "$RD_PUBLIC_DIR" commit -q --allow-empty -m main
git -C "$RD_PUBLIC_DIR" push -q origin main
remote_has() { git -C "$SCRATCH/public.git" rev-parse --verify --quiet "refs/heads/$1" > /dev/null; }
RECORD="$TREE/.git/rd-verified-ci"
# Every case starts without a recorded green unless it says KEEP=1.
public_ci() {
    rm -f "$FAKE/gh.calls" "$FAKE/export.args"
    [[ "${KEEP:-0}" -eq 1 ]] || rm -f "$RECORD"
    run_status "$TREE/scripts/public-ci.sh" "$@"
}

# --- the platform list ---------------------------------------------------------------------------
# shellcheck source=../lib/public-ci.sh
source "$ROOT/scripts/lib/public-ci.sh"
expect "short names become ci.yml's runner images" '["ubuntu-24.04","windows-2025"]' "$(rd_public_ci_platforms linux,windows)"
expect "a runner image is taken as it is" '["macos-15","windows-2022"]' "$(rd_public_ci_platforms macos,windows-2022)"
run_status rd_public_ci_platforms linux,beos
expect_status "an unknown platform is refused" 2

# ci.yml's `jobs` input (RD-1120-07): `[]` once recorded Linux and Windows greens cover the tree.
JOBS_TREE="$(git -C "$TREE" rev-parse 'HEAD^{tree}')"
expect "no record: the default, every once-per-run job" "" "$(rd_public_ci_once_jobs "$TREE" "$JOBS_TREE")"
echo "ubuntu-24.04 $JOBS_TREE x" > "$RECORD"
expect "Linux alone on record: still every one" "" "$(rd_public_ci_once_jobs "$TREE" "$JOBS_TREE")"
echo "windows-2025 $JOBS_TREE x" >> "$RECORD"
expect "Linux and Windows on record: none" "[]" "$(rd_public_ci_once_jobs "$TREE" "$JOBS_TREE")"
rm -f "$RECORD"

public_ci integration/1.4-w4 --platforms amiga
expect_status "public-ci.sh refuses it before exporting anything" 2
expect_true "nothing was exported" '[[ ! -f "$FAKE/export.args" ]]'
public_ci no/such-branch
expect_status "a branch that does not exist" 2
public_ci
expect_status "no branch at all" 2

# --- a dispatched run, green ---------------------------------------------------------------------
echo "1 completed success https://example.invalid/runs/1 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms linux,windows
expect_status "green on the named platforms" 0
expect_output "says so" "integration/1.4-w4"
expect "the export: the workspace version, the branch's commit, ci/<flattened name>, no push CI" \
    "1.4.0 --ref $(git -C "$TREE" rev-parse integration/1.4-w4) --branch ci/integration-1.4-w4 --skip-push-ci" \
    "$(cat "$FAKE/export.args")"
expect_true "ci.yml is started on that branch with the JSON list" \
    'grep -qF "workflow run ci.yml --repo owner/repo --ref ci/integration-1.4-w4 -f platforms=[\"ubuntu-24.04\",\"windows-2025\"]" "$FAKE/gh.calls"'
expect_true "and only the dispatched run is watched" 'grep -q "^run list .*--event workflow_dispatch" "$FAKE/gh.calls"'
expect_true "the public branch is deleted" '! remote_has ci/integration-1.4-w4'

expect "the green is recorded per platform, for the branch's tree" \
    "ubuntu-24.04 $(git -C "$TREE" rev-parse 'integration/1.4-w4^{tree}')|windows-2025 $(git -C "$TREE" rev-parse 'integration/1.4-w4^{tree}')" \
    "$(cut -d' ' -f1,2 "$RECORD" | paste -sd'|' -)"

# --- what is green already is not run again (RD-160-06) -------------------------------------------
KEEP=1 public_ci integration/1.4-w4 --platforms linux,windows
expect_status "every named platform green for this tree: passes" 0
expect_output "without a run" "nothing was run"
expect_true "nothing exported" '[[ ! -f "$FAKE/export.args" ]]'
expect_true "nothing asked of gh" '[[ ! -f "$FAKE/gh.calls" ]]'

KEEP=1 public_ci integration/1.4-w4
expect_status "without platforms: only the one not yet green" 0
expect_output "naming what it relies on" "windows-2025: green for this tree already"
expect_true "macOS alone is dispatched" \
    'grep -qF "workflow run ci.yml --repo owner/repo --ref ci/integration-1.4-w4 -f platforms=[\"macos-15\"]" "$FAKE/gh.calls"'
expect_true "without the once-per-run jobs the Linux and Windows runs passed (RD-1120-07)" \
    'grep -q "platforms=\[\"macos-15\"\] -f jobs=\[\]$" "$FAKE/gh.calls"'
expect_true "with [skip ci] on the export" 'grep -q -- "--skip-push-ci" "$FAKE/export.args"'
expect "and recorded" "3" "$(wc -l < "$RECORD")"

# The release candidate: the same content plus documentation and a version bump.
git -C "$TREE" checkout -q integration/1.4-w4
printf '[workspace.package]\nversion = "1.4.0"\n' > "$TREE/Cargo.toml"
echo "## [1.4.0]" > "$TREE/CHANGELOG.md"
git -C "$TREE" add -A
git -C "$TREE" commit -qm "chore(release): 1.4.0"
git -C "$TREE" checkout -q development
KEEP=1 public_ci integration/1.4-w4
expect_status "a tree differing only in documentation and version lines: passes" 0
expect_output "saying which green it relies on" "differs only in documentation and version lines"
expect_true "without a run" '[[ ! -f "$FAKE/export.args" ]]'
git -C "$TREE" branch -q -f integration/1.4-w4 integration/1.4-w4~1

# --- without platforms: all three, dispatched ----------------------------------------------------
public_ci integration/1.4-w4
expect_status "green on every platform" 0
expect_true "ci.yml is dispatched for all three" \
    'grep -qF "platforms=[\"ubuntu-24.04\",\"windows-2025\",\"macos-15\"]" "$FAKE/gh.calls"'
expect_true "with every once-per-run job, ci.yml's default" '! grep -q -- "-f jobs=" "$FAKE/gh.calls"'
expect_true "and no release workflow without --release-workflows" '! grep -q "^workflow run e2e.yml" "$FAKE/gh.calls"'

# --- the release workflows beside ci.yml (RD-1270-10) --------------------------------------------
dispatched_workflows() {
    sed -n 's|^workflow run \([a-z0-9-]*\.yml\) --repo owner/repo --ref ci/integration-1.4-w4$|\1|p' "$FAKE/gh.calls" \
        | paste -sd'|' -
}
echo "11 completed success https://example.invalid/runs/11 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms linux,windows --release-workflows
expect_status "ci.yml and the release workflows, green" 0
expect_true "ci.yml for the named platforms" \
    'grep -qF "workflow run ci.yml --repo owner/repo --ref ci/integration-1.4-w4 -f platforms=[\"ubuntu-24.04\",\"windows-2025\"]" "$FAKE/gh.calls"'
expect "beside it each release workflow with its defaults, on the same branch" \
    "e2e.yml|recovery.yml|self-update.yml|installers.yml" "$(dispatched_workflows)"
expect "every green recorded, the workflows under their file names" \
    "e2e.yml|installers.yml|recovery.yml|self-update.yml|ubuntu-24.04|windows-2025" \
    "$(cut -d' ' -f1 "$RECORD" | sort | paste -sd'|' -)"

KEEP=1 public_ci integration/1.4-w4 --release-workflows
expect_status "the workflows green on record, macOS not" 0
expect_true "macOS alone is dispatched" 'grep -qF "platforms=[\"macos-15\"]" "$FAKE/gh.calls"'
expect "and no release workflow again" "" "$(dispatched_workflows)"
expect_output "naming the green it relies on" "e2e.yml: green for this tree already"

# The release candidate: the same content plus documentation and a version bump. Self-update
# raises the tree's own version, so its green before the bump covers the candidate too.
git -C "$TREE" checkout -q integration/1.4-w4
printf '[workspace.package]\nversion = "1.4.0"\n' > "$TREE/Cargo.toml"
echo "## [1.4.0]" > "$TREE/CHANGELOG.md"
git -C "$TREE" add -A
git -C "$TREE" commit -qm "chore(release): 1.4.0"
git -C "$TREE" checkout -q development
KEEP=1 public_ci integration/1.4-w4 --release-workflows
expect_status "the candidate: every platform and workflow covered" 0
expect_output "the workflows by the integration tree's greens" \
    "self-update.yml: green already for tree $(git -C "$TREE" rev-parse 'integration/1.4-w4~1^{tree}' | cut -c1-12)"
expect_true "nothing run" '[[ ! -f "$FAKE/export.args" ]]'
git -C "$TREE" branch -q -f integration/1.4-w4 integration/1.4-w4~1

grep -v '\.yml ' "$RECORD" > "$SCRATCH/record" && mv "$SCRATCH/record" "$RECORD"
KEEP=1 public_ci integration/1.4-w4 --platforms linux,windows --release-workflows
expect_status "the platforms on record, the workflows not" 0
expect_true "ci.yml is not dispatched" '! grep -q "^workflow run ci.yml" "$FAKE/gh.calls"'
expect "the workflows are" "e2e.yml|recovery.yml|self-update.yml|installers.yml" "$(dispatched_workflows)"

printf '%s\n' "12 in_progress - https://example.invalid/runs/12 CI" \
    "13 completed failure https://example.invalid/runs/13 E2E" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms linux,windows --release-workflows
expect_status "a red release workflow fails" 1
expect_output "at once, naming it, while ci.yml still runs" \
    "the public CI is red: run E2E: failure (https://example.invalid/runs/13); the wait ends here"
expect "after one look" "1" "$(grep -c "^run list" "$FAKE/gh.calls")"
expect_true "the public branch is deleted all the same" '! remote_has ci/integration-1.4-w4'
expect_true "and nothing is recorded" '[[ ! -s "$RECORD" ]]'

# --- ci.yml first, the release workflows once its platform jobs have runners (RD-1560-30) -------
# How many looks at ci.yml's jobs came before the first release workflow was dispatched.
looks_before_workflows() {
    awk '/^run view 14 .*--json jobs/ { looks++ } /^workflow run e2e.yml/ { print looks + 0; exit }' "$FAKE/gh.calls"
}
echo "14 in_progress - https://example.invalid/runs/14 CI" > "$FAKE/runs"
printf '%s\n' "completed success https://example.invalid/jobs/140 web" \
    "queued - https://example.invalid/jobs/141 rust (windows-2025)" > "$FAKE/jobs-14"
printf '%s\n' "completed success https://example.invalid/jobs/140 web" \
    "in_progress - https://example.invalid/jobs/141 rust (windows-2025)" > "$FAKE/jobs-14.next"
printf '%s\n' "14 completed success https://example.invalid/runs/14 CI" \
    "14 completed success https://example.invalid/runs/14 CI" > "$FAKE/view-14"
RD_PUBLIC_CI_HEAD_START=600 public_ci integration/1.4-w4 --platforms windows --release-workflows
expect_status "ci.yml with a head start, then the workflows: green" 0
expect_output "saying why they follow" "ci.yml's platform jobs have their runners; the release workflows follow"
expect "dispatched after the look that saw rust (windows-2025) on its runner, not before" "2" "$(looks_before_workflows)"
expect_true "ci.yml dispatched first" '[[ "$(grep -m1 "^workflow run" "$FAKE/gh.calls")" == "workflow run ci.yml "* ]]'
expect "every workflow still dispatched" "e2e.yml|recovery.yml|self-update.yml|installers.yml" "$(dispatched_workflows)"

echo "queued - https://example.invalid/jobs/141 rust (windows-2025)" > "$FAKE/jobs-14"
printf '%s\n' "14 completed success https://example.invalid/runs/14 CI" \
    "14 completed success https://example.invalid/runs/14 CI" > "$FAKE/view-14"
echo 0 > "$FAKE/clock"
RD_PUBLIC_CI_CLOCK="$FAKE/clock" RD_PUBLIC_CI_HEAD_START=2 public_ci integration/1.4-w4 --platforms windows --release-workflows
expect_status "a Windows job that never gets a runner holds nothing" 0
expect_output "the workflows follow at the limit" "are not all on a runner after 2s; the release workflows follow anyway"
expect "after two looks on the stand-in clock" "2" "$(looks_before_workflows)"
rm -f "$FAKE/jobs-14" "$FAKE/view-14"

echo "15 completed failure https://example.invalid/runs/15 CI" > "$FAKE/runs"
RD_PUBLIC_CI_HEAD_START=600 public_ci integration/1.4-w4 --platforms windows --release-workflows
expect_status "a ci.yml run that ended before its platform jobs: red" 1
expect_output "the workflows follow at once" "ci.yml's run 15 has ended; the release workflows follow"
expect "dispatched all the same" "e2e.yml|recovery.yml|self-update.yml|installers.yml" "$(dispatched_workflows)"

# --- red, and a run that never finishes ----------------------------------------------------------
printf '%s\n' "2 completed success https://example.invalid/runs/2 web" \
    "3 completed failure https://example.invalid/runs/3 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms windows
expect_status "a red run fails" 1
expect_output "naming the run" "completed failure CI https://example.invalid/runs/3"
expect_output "and how to read it" "scripts/ci-log.sh"
expect_true "the public branch is deleted, red as well" '! remote_has ci/integration-1.4-w4'
expect_true "and nothing is recorded" '[[ ! -s "$RECORD" ]]'

echo "4 completed cancelled https://example.invalid/runs/4 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms windows
expect_status "a cancelled run is not green" 1

echo "5 in_progress - https://example.invalid/runs/5 CI" > "$FAKE/runs"
echo "5 completed success https://example.invalid/runs/5 CI" > "$FAKE/runs.next"
RD_PUBLIC_CI_TIMEOUT=0 public_ci integration/1.4-w4 --platforms windows
expect_status "a run still going is waited for past the start deadline" 0
expect_true "and looked at until it finished" '[[ $(grep -c "^run list" "$FAKE/gh.calls") -eq 2 ]]'

echo "6 in_progress - https://example.invalid/runs/6 CI" > "$FAKE/runs"
RD_PUBLIC_CI_CEILING=0 public_ci integration/1.4-w4 --platforms windows
expect_status "a run past the ceiling fails" 1
expect_output "saying so" "did not finish within 0s"
expect_true "the public branch is deleted" '! remote_has ci/integration-1.4-w4'

# --- a job that fails while its run goes on: the wait ends there (RD-1100-13, RD-1270-10) --------
echo "7 in_progress - https://example.invalid/runs/7 CI" > "$FAKE/runs"
echo "in_progress - https://example.invalid/jobs/72 rust (ubuntu-24.04)" > "$FAKE/jobs-7"
printf '%s\n' "in_progress - https://example.invalid/jobs/72 rust (ubuntu-24.04)" \
    "completed failure https://example.invalid/jobs/71 rust (windows-2025)" > "$FAKE/jobs-7.next"
public_ci integration/1.4-w4 --platforms linux,windows
expect_status "a run with a failed job fails" 1
expect_output "the failed job is named with how to read it" \
    "!! rust (windows-2025): failure — scripts/ci-log.sh https://example.invalid/jobs/71"
expect_output "and the wait ends with its name" \
    "the public CI is red: rust (windows-2025): failure (https://example.invalid/jobs/71); the wait ends here"
expect "at the look that saw it, while its run still goes on" "2" \
    "$(grep -c '^run view 7 --repo owner/repo --json jobs' "$FAKE/gh.calls")"
expect "a job that did not change is not printed again" "1" \
    "$(grep -c 'rust (ubuntu-24.04): started' <<< "$output")"
expect_true "and nothing is recorded" '[[ ! -s "$RECORD" ]]'
expect_true "nothing claims the deleted branch is kept" '[[ "$output" != *"is kept"* ]]'
expect_true "and a failed job is not one to run again" '[[ "$output" != *"gh run rerun"* ]]'
rm -f "$FAKE/jobs-7"

# --- a job GitHub cancelled without a runner is no failed one (RD-1580-04) -----------------------
# With the reruns switched off; what they do is public-ci-no-runner.sh (RD-1670-04).
echo "8 in_progress - https://example.invalid/runs/8 CI" > "$FAKE/runs"
echo "completed no-runner https://example.invalid/jobs/81 rust (macos-15)" > "$FAKE/jobs-8"
RD_PUBLIC_CI_RERUNS=0 public_ci integration/1.4-w4 --platforms macos
expect_status "a job without a runner holds the gate" 1
expect_output "it is named as such" "rust (macos-15): cancelled by GitHub, no runner took it"
expect_output "with the way on" "gh run rerun 8 --repo owner/repo --failed"
expect_true "and not as a failure to read" '[[ "$output" != *"!! rust (macos-15)"* ]]'
expect_true "nothing is run again by itself" '! grep -q "^run rerun" "$FAKE/gh.calls"'
rm -f "$FAKE/jobs-8"

# --- a run seen, then an empty list and failed looks, then finished (RD-1120-06, audit A3) --------
# 1.11 wave 2: the list came back empty after the run had been seen, and past the start deadline
# that read as "no CI run appeared". Seen once, a run is asked for by its id, and a failed or empty
# answer keeps what was seen last.
echo "8 in_progress - https://example.invalid/runs/8 CI" > "$FAKE/runs"
: > "$FAKE/runs.next"
printf '%s\n' FAIL EMPTY "8 in_progress - https://example.invalid/runs/8 CI" \
    "8 completed success https://example.invalid/runs/8 CI" \
    "8 completed success https://example.invalid/runs/8 CI" > "$FAKE/view-8"
RD_PUBLIC_CI_TIMEOUT=0 public_ci integration/1.4-w4 --platforms windows
expect_status "a run seen, then an empty list and failed looks, then green: green" 0
expect_true "past the start deadline without giving up" '! grep -q "no CI run appeared" <<< "$output"'
expect_true "asked for by its id after the first look" 'grep -q "^run view 8 --repo owner/repo --json databaseId,status,conclusion,name,url" "$FAKE/gh.calls"'
expect "every view answer used, the second completed one as the confirmation" "" "$(cat "$FAKE/view-8")"
expect "completed confirmed by a second list" "2" "$(grep -c "^run list" "$FAKE/gh.calls")"
expect_true "and recorded" 'grep -q "^windows-2025 " "$RECORD"'

# The confirmation finds a run that appeared meanwhile, and waits for it too.
echo "9 completed success https://example.invalid/runs/9 CI" > "$FAKE/runs"
printf '%s\n' "9 completed success https://example.invalid/runs/9 CI" \
    "10 in_progress - https://example.invalid/runs/10 web" > "$FAKE/runs.next"
printf '%s\n' "10 completed failure https://example.invalid/runs/10 web" \
    "10 completed failure https://example.invalid/runs/10 web" > "$FAKE/view-10"
public_ci integration/1.4-w4 --platforms windows
expect_status "a run that appeared before the confirmation decides: red" 1
expect_output "naming it" "completed failure web https://example.invalid/runs/10"
rm -f "$FAKE/view-10"

# --- a green run an interrupted run left on the branch, same tree: adopted, not run again --------
# The stub export commits nothing, so every export carries the tree of the public main.
MAIN_SHA="$(git -C "$RD_PUBLIC_DIR" rev-parse main)"
printf '%s\n' "20 .github/workflows/ci.yml $MAIN_SHA" "21 .github/workflows/e2e.yml $MAIN_SHA" > "$FAKE/api-runs"
printf '%s\n' "completed success https://example.invalid/jobs/201 rust (ubuntu-24.04)" \
    "completed success https://example.invalid/jobs/202 rust (windows-2025)" \
    "completed skipped https://example.invalid/jobs/203 rust (macos-15)" > "$FAKE/jobs-20"
echo "22 completed success https://example.invalid/runs/22 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --release-workflows
expect_status "Linux, Windows and E2E green on the branch: green" 0
expect_output "naming the run it relies on" \
    "ubuntu-24.04: green already on ci/integration-1.4-w4 for this content (run 20); recorded, not run again"
expect_true "macOS alone is dispatched, without the once-per-run jobs" \
    'grep -q "platforms=\[\"macos-15\"\] -f jobs=\[\]$" "$FAKE/gh.calls"'
expect_true "E2E is not dispatched again" '! grep -q "^workflow run e2e.yml" "$FAKE/gh.calls"'
expect_true "Recovery is" 'grep -q "^workflow run recovery.yml" "$FAKE/gh.calls"'
expect_true "the adopted greens are recorded" \
    'grep -q "^windows-2025 " "$RECORD" && grep -q "^e2e.yml " "$RECORD" && grep -q "^macos-15 " "$RECORD"'

printf '%s\n' "31 .github/workflows/recovery.yml $MAIN_SHA" "32 .github/workflows/self-update.yml $MAIN_SHA" \
    "33 .github/workflows/installers.yml $MAIN_SHA" >> "$FAKE/api-runs"
echo "completed success https://example.invalid/jobs/204 rust (macos-15)" >> "$FAKE/jobs-20"
public_ci integration/1.4-w4 --release-workflows
expect_status "everything green on the branch: green" 0
expect_true "nothing is dispatched" '! grep -q "^workflow run" "$FAKE/gh.calls"'
expect_true "the public branch is deleted" '! remote_has ci/integration-1.4-w4'
expect "every image and workflow recorded" "7" "$(wc -l < "$RECORD")"

echo other > "$RD_PUBLIC_DIR/other"
git -C "$RD_PUBLIC_DIR" add other
git -C "$RD_PUBLIC_DIR" commit -qm other
echo "20 .github/workflows/ci.yml $(git -C "$RD_PUBLIC_DIR" rev-parse HEAD) " > "$FAKE/api-runs"
git -C "$RD_PUBLIC_DIR" reset -q --hard HEAD~1
public_ci integration/1.4-w4 --platforms linux
expect_status "a green run on another tree" 0
expect_true "counts for nothing" 'grep -q "^workflow run ci.yml .*ubuntu-24.04" "$FAKE/gh.calls"'

printf '%s\n' "20 .github/workflows/ci.yml $MAIN_SHA" > "$FAKE/api-runs"
RD_PUBLIC_CI_ADOPT=0 public_ci integration/1.4-w4 --platforms linux
expect_status "with adoption switched off" 0
expect_true "the platform runs again" 'grep -q "^workflow run ci.yml .*ubuntu-24.04" "$FAKE/gh.calls"'
rm -f "$FAKE/api-runs" "$FAKE/jobs-20"

# --- runs an earlier attempt left on the same commit (RD-1550-01) -------------------------------
# The candidate's export makes the same commit again for the same tree, so the red runs of a first
# attempt lie on the branch and commit the second one dispatches for: they are not waited for.
echo 40 > "$FAKE/earlier"
printf '%s\n' "40 completed failure https://example.invalid/runs/40 CI" \
    "41 completed success https://example.invalid/runs/41 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms windows
expect_status "an earlier red run, the new one green: green" 0
expect_output "naming the earlier run as not waited for" \
    "1 earlier run(s) on ci/integration-1.4-w4 at"
expect_output "by its id" "are not waited for: 40"
expect_true "the earlier run is never asked for" '! grep -q "^run view 40 " "$FAKE/gh.calls"'
expect_true "the new one is recorded" 'grep -q "^windows-2025 " "$RECORD"'

printf '%s\n' "40 completed failure https://example.invalid/runs/40 CI" \
    "41 completed failure https://example.invalid/runs/41 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms windows
expect_status "an earlier red run, the new one red: red" 1
expect_output "naming the new run" \
    "the public CI is red: run CI: failure (https://example.invalid/runs/41)"
expect_true "and not the earlier one" '! grep -q "runs/40" <<< "$output"'

rm -f "$FAKE/earlier"
echo "41 completed success https://example.invalid/runs/41 CI" > "$FAKE/runs"
public_ci integration/1.4-w4 --platforms windows
expect_status "no earlier run: green as before" 0
expect_true "naming none" '! grep -q "earlier run" <<< "$output"'
expect_true "the run is watched" 'grep -q "^run view 41 " "$FAKE/gh.calls"'

# An earlier green of the same tree is still adopted beside a red one it passes over.
printf '%s\n' 39 40 > "$FAKE/earlier"
echo "40 .github/workflows/ci.yml $MAIN_SHA" > "$FAKE/api-runs"
printf '%s\n' "completed success https://example.invalid/jobs/401 rust (ubuntu-24.04)" \
    "completed success https://example.invalid/jobs/402 rust (windows-2025)" \
    "completed skipped https://example.invalid/jobs/403 rust (macos-15)" > "$FAKE/jobs-40"
printf '%s\n' "39 completed failure https://example.invalid/runs/39 CI" \
    "40 completed success https://example.invalid/runs/40 CI" \
    "41 completed success https://example.invalid/runs/41 CI" > "$FAKE/runs"
public_ci integration/1.4-w4
expect_status "an earlier green adopted, an earlier red passed over: green" 0
expect_output "naming the adopted run" \
    "ubuntu-24.04: green already on ci/integration-1.4-w4 for this content (run 40); recorded, not run again"
expect_true "macOS alone is dispatched" \
    'grep -q "platforms=\[\"macos-15\"\] -f jobs=\[\]$" "$FAKE/gh.calls"'
expect_true "the red run is never asked for" '! grep -q "^run view 39 " "$FAKE/gh.calls"'
expect "all three recorded" "3" "$(wc -l < "$RECORD")"
rm -f "$FAKE/earlier" "$FAKE/api-runs" "$FAKE/jobs-40"

# --- never a run --------------------------------------------------------------------------------
rm -f "$FAKE/runs"
RD_PUBLIC_CI_TIMEOUT=0 public_ci integration/1.4-w4 --platforms windows
expect_status "no run at all fails at the start deadline" 1
expect_output "saying so" "no CI run appeared within 0s"
# Two seconds on the stand-in clock, which each look moves by one: under load a wall-clock second
# held one look (RD-1300-02).
echo 0 > "$FAKE/clock"
RD_PUBLIC_CI_CLOCK="$FAKE/clock" RD_PUBLIC_CI_TIMEOUT=2 public_ci integration/1.4-w4 --platforms windows
expect_status "nor within a deadline that is waited for" 1
expect "after more than one look, and none past the deadline" "2" "$(grep -c "^run list" "$FAKE/gh.calls")"
expect_output "saying so" "no CI run appeared within 2s"

# --- a tree on its way to a release (RD-1740-04) ---------------------------------------------------
echo "1 completed success https://example.invalid/runs/1 CI" > "$FAKE/runs"
BASELINES_FILE="$TREE/crates/rd-db/tests/database/migration_forward.rs"
mkdir -p "$(dirname "$BASELINES_FILE")"
echo 'const BASELINES: &[(&str, i64)] = &[("1.3.0", 5), ("1.4.0", 7)];' > "$BASELINES_FILE"
printf '[workspace.package]\nversion = "1.3.0"\n' > "$TREE/Cargo.toml"
git -C "$TREE" checkout -q -b coming && git -C "$TREE" add -A && git -C "$TREE" commit -qm coming
public_ci coming --platforms windows
expect_status "baselines ahead of the version: green" 0
expect_true "and the tests are told the coming release" \
    'grep -qF "platforms=[\"windows-2025\"] -f release_version=1.4.0" "$FAKE/gh.calls"'

finish_tests public-ci
