#!/usr/bin/env bash
#
# The evidence machinery of scripts/release-pipeline.sh (RD-140-22), for what it refuses: the
# gate before the tag passes only when every required step of *this* run has a passing,
# non-empty record, and run_step reads a step's exit status through the tee and counts a silent
# success as missing evidence. The `public-ci` step dispatches ci.yml and the release workflows
# that no recorded green covers, and a red one holds the tag (RD-1120-07).
#
# The pipeline is sourced with RELEASE_PIPELINE_LIB=1 from a scratch copy, so its evidence log
# lands in the scratch tree and not in this checkout's artifacts/.
#
#   scripts/tests/release-evidence.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
TREE="$SCRATCH/tree"
mkdir -p "$TREE/scripts/lib"
cp "$ROOT/scripts/release-pipeline.sh" "$TREE/scripts/"
cp "$ROOT/scripts/lib/"{lock,lanes,build-slots,machine,verified,verified-ci,jobs,public-ci,public-ci-rerun,release-tag,release-evidence,release-lanes,release-refs,release-steps-build,release-steps-publish,workspace-version,inert-paths}.sh "$TREE/scripts/lib/"
git init -q -b development "$TREE"
# artifacts/ is gitignored in the repository, as the evidence log must not change the tree it records.
printf 'artifacts/\n' >> "$TREE/.git/info/exclude"
git -C "$TREE" commit -q --allow-empty -m base

# Each case runs in a subshell of its own: the pipeline's `exit` on a failed step must end the
# case, not this script.
pipeline() {
    # shellcheck disable=SC1091  # the scratch copy
    RELEASE_PIPELINE_LIB=1 source "$TREE/scripts/release-pipeline.sh" 9.9.9
}
LOG="$TREE/artifacts/release-evidence-9.9.9.log"
record_all() {
    local id
    for id in "${GATE_REQUIRES[@]}"; do
        printf '##RD-STEP id=%s nonce=%s version=9.9.9 exit=0 bytes=12 started=x ended=y tree=%s\n' "$id" "$NONCE" "$(step_tree)" >> "$LOG"
    done
}

run_status bash -c "$(declare -f pipeline record_all); LOG='$LOG'; TREE='$TREE'
    pipeline; record_all; step_evidence_gate"
expect_status "every required step green and non-empty: the gate passes" 0
expect_output "and says so" "have passing, non-empty evidence"

gate_with() {
    run_status bash -c "$(declare -f pipeline record_all); LOG='$LOG'; TREE='$TREE'
        pipeline; record_all; $1; step_evidence_gate"
}

gate_with "sed -i '/id=smoke /d' \"\$LOG\""
expect_status "a step without a record: refused" 1
expect_output "naming it" "smoke              NO EVIDENCE"

gate_with "sed -i '/id=compat /d' \"\$LOG\""
expect_status "the compatibility gate is required evidence (RD-170-08)" 1
expect_output "naming it" "compat             NO EVIDENCE"

run_status bash "$TREE/scripts/release-pipeline.sh" 9.9.9 --plan
expect_status "--plan prints the steps" 0
expect "--plan: the advisories and compat right after preflight, before the long steps" \
    "  - advisories   - compat" "$(grep -A2 -x -- '  - preflight' <<< "$output" | tail -2 | paste -sd' ')"
expect_output "--plan without --push: no candidate, no second look at the advisories" \
    "  - advisories-again (skipped: --push not given)"

gate_with "printf '##RD-STEP id=test nonce=%s version=9.9.9 exit=101 bytes=5 started=x ended=y\n' \"\$NONCE\" >> \"\$LOG\""
expect_status "the last attempt at a step failed: refused" 1
expect_output "with its exit code" "exit=101"

gate_with "printf '##RD-STEP id=web nonce=%s version=9.9.9 exit=0 bytes=0 started=x ended=y\n' \"\$NONCE\" >> \"\$LOG\""
expect_status "a green step without output: refused" 1
expect_output "as missing evidence" "exit=0 but 0 bytes of output"

gate_with "sed -i \"/id=commit /s/nonce=\$NONCE/nonce=an-older-run/\" \"\$LOG\""
expect_status "a record from another run counts for nothing" 1
expect_output "for the step it belonged to" "commit             NO EVIDENCE"

gate_with "printf '##RD-STEP id=test nonce=%s version=9.9.9 exit=1 bytes=5 started=x ended=y\n' \"\$NONCE\" >> \"\$LOG\"; printf '##RD-STEP id=test nonce=%s version=9.9.9 exit=0 bytes=9 started=x ended=y tree=%s\n' \"\$NONCE\" \"\$(step_tree)\" >> \"\$LOG\""
expect_status "a failure fixed by a later green attempt: passes" 0

gate_with "sed -i '/^##RD-RELEASE/d' \"\$LOG\""
expect_status "a log without this run's header: refused" 1

run_step_case() {
    run_status bash -c "$(declare -f pipeline); TREE='$TREE'; pipeline; $1"
}
run_step_case "run_step smoke bash -c 'echo some output; exit 7'"
expect_status "run_step: the step's own exit code, read through the tee" 7
expect_output "and the pipeline stops" "[smoke] failed with exit 7"
run_step_case "run_step smoke true"
expect_status "run_step: a silent success is missing evidence" 1
expect_output "said as such" "that is missing evidence, not a pass"
run_step_case "run_step smoke echo fine; grep -c '^##RD-STEP id=smoke .* exit=0 bytes=5 ' \"\$LOG\""
expect_status "run_step: a passing step records its exit and bytes" 0

# --resume against a changed tree (PIPE-09): the marker carries the tree the step left; the same
# tree keeps the green, a fix between the stop and the resume runs the step again.
run_step_case "run_step smoke echo fine > /dev/null; [[ \"\$(marker_field \"\$(last_marker smoke)\" tree)\" == \"\$(rd_worktree_tree \"\$TREE\")\" ]]"
expect_status "run_step: the marker carries the tree the step left" 0
run_step_case "run_step smoke echo fine > /dev/null; RESUME=1; resume_tree_check; step_is_green smoke && echo GREEN-STANDS"
expect_status "--resume on the same tree" 0
expect_output "keeps the green step" "GREEN-STANDS"
expect_output "saying so" "its green steps stand"
run_step_case "run_step preflight echo fine > /dev/null; run_step smoke echo fine > /dev/null
    echo fix > '$TREE/pipe09-fix'; RESUME=1
    resume_tree_check; step_is_green smoke || echo RUNS-AGAIN
    step_is_green preflight && echo PREFLIGHT-STANDS
    [[ -z \"\$(last_marker smoke)\" ]] && echo NO-RECORD-FOR-THE-GATE
    resume_tree_check
    run_step smoke echo again > /dev/null; step_is_green smoke && echo GREEN-AGAIN"
rm -f "$TREE/pipe09-fix"
expect_status "--resume after a fix" 0
expect_output "says the tree changed" "the tree changed since the last step"
expect_output "runs the green step again" "RUNS-AGAIN"
expect_output "but not the start gate, which wants a committed tree" "PREFLIGHT-STANDS"
expect_output "whose old record the gate no longer counts" "NO-RECORD-FOR-THE-GATE"
expect "a second resume on the fixed tree changes nothing more" 1 "$(grep -c '^##RD-TREE-CHANGED' "$LOG")"
expect_output "and the new attempt is green" "GREEN-AGAIN"
run_step_case "printf '##RD-STEP id=smoke nonce=%s version=9.9.9 exit=0 bytes=5 started=x ended=y\n' \"\$NONCE\" >> \"\$LOG\"
    RESUME=1; resume_tree_check > /dev/null; step_is_green smoke || echo RUNS-AGAIN"
expect_output "a marker without a tree counts as changed" "RUNS-AGAIN"

# Per step (RD-1270-12): a green stands across a change of the tree when the diff from the tree it
# recorded misses everything the step reads. Every required step is green, then $1 changes the
# tree, the resume decides, the steps not carried run again, and the gate judges the log.
reuse_case() {
    run_step_case "for id in \"\${GATE_REQUIRES[@]}\"; do run_step \"\$id\" echo fine > /dev/null; done
        mkdir -p \"\$(dirname '$TREE/$1')\"; echo change > '$TREE/$1'; RESUME=1; resume_tree_check
        for id in sign-plugins build-linux build-windows clippy web test smoke; do
            step_is_green \"\$id\" && echo \"KEPT \$id\" || echo \"AGAIN \$id\"
        done
        $2"
    rm -rf "$TREE/web" "$TREE/crates" "$TREE/README.md"
}
reuse_case web/e2e/extension.e2e.mjs "for id in \"\${GATE_REQUIRES[@]}\"; do
        step_is_green \"\$id\" || run_step \"\$id\" echo again > /dev/null; done
    step_evidence_gate; grep '^##RD-STEP id=build-linux .* reused=' \"\$LOG\""
expect_status "a change under web/e2e/: the resumed run passes the gate" 0
for id in sign-plugins build-linux build-windows clippy; do
    expect_output "web/e2e/ leaves $id green" "KEPT $id"
done
for id in web test smoke; do
    expect_output "web/e2e/ runs $id again" "AGAIN $id"
done
expect_output "saying which and why" "[build-linux] stands: the change touches nothing it reads"
expect_output "and why the others run" "[web] runs again: the change touches web/e2e/extension.e2e.mjs"
expect_true "the carried marker names the tree it was recorded for and the tree it was carried to" \
    '[[ "$output" =~ build-linux\ .*\ tree=[0-9a-f]{40}\ reused=[0-9a-f]{40} ]]'
expect_output "the gate counts the carried records" "build-linux        exit=0"

reuse_case crates/rd-core/src/lib.rs ""
for id in sign-plugins build-linux build-windows clippy test; do
    expect_output "a change under crates/ runs $id again" "AGAIN $id"
done

reuse_case README.md ""
expect_output "README.md, which the packages carry, runs them again" "AGAIN build-windows"
expect_output "but not the Rust or the web half" "KEPT clippy"

# The gate as strict as before: a carried record whose diff touches what the step reads is no
# evidence, whoever wrote it; one whose trees git cannot compare neither.
reuse_case web/e2e/extension.e2e.mjs "echo touch > '$TREE/web/main.ts'
    sed -i '/ reused=/s/ tree=[^ ]*/ tree='\"\$(rd_worktree_tree '$TREE')\"'/' \"\$LOG\"
    step_is_green build-linux || echo FORGED-CARRY-REFUSED
    for id in \"\${GATE_REQUIRES[@]}\"; do
        [[ \$id == build-* ]] || step_is_green \"\$id\" || run_step \"\$id\" echo again > /dev/null; done
    step_evidence_gate"
expect_status "a carried record whose diff touches the step's inputs: the gate refuses" 1
expect_output "step_is_green does not take it" "FORGED-CARRY-REFUSED"
expect_output "and the gate names the step" "build-linux        NO EVIDENCE"
reuse_case web/e2e/extension.e2e.mjs "sed -i '/ reused=/s/ reused=[^ ]*/ reused=none/' \"\$LOG\"
    step_is_green sign-plugins || echo NO-TREE-REFUSED"
expect_output "a carried record without a comparable tree: refused" "NO-TREE-REFUSED"

# The public CI with every platform green on record for this content: no run (RD-160-06). The gh
# here refuses everything, so a step that wanted GitHub fails.
mkdir -p "$SCRATCH/bin"
printf '#!/usr/bin/env bash\necho "gh must not be called" >&2\nexit 1\n' > "$SCRATCH/bin/gh"
chmod +x "$SCRATCH/bin/gh"
tree="$(git -C "$TREE" rev-parse 'HEAD^{tree}')"
printf '%s %s 2026-09-28T00:00:00+00:00\n' ubuntu-24.04 "$tree" windows-2025 "$tree" > "$TREE/.git/rd-verified-ci"
run_step_case "PATH='$SCRATCH/bin':\$PATH step_public_ci"
expect_status "public-ci with macOS not yet green: needs a run" 1
expect_output "and names it" "macos-15: to run"
printf '%s %s 2026-09-28T00:00:00+00:00\n' macos-15 "$tree" >> "$TREE/.git/rd-verified-ci"
run_step_case "PATH='$SCRATCH/bin':\$PATH step_public_ci"
expect_status "public-ci with every platform but no release workflow green on record: needs a run" 1
expect_output "and names them" "installers.yml: to run"
for workflow in e2e.yml recovery.yml self-update.yml installers.yml; do
    printf '%s %s 2026-09-28T00:00:00+00:00\n' "$workflow" "$tree" >> "$TREE/.git/rd-verified-ci"
done
run_step_case "PATH='$SCRATCH/bin':\$PATH step_public_ci"
expect_status "public-ci with every platform and release workflow green on record: passes without gh" 0
expect_output "saying so" "the public CI is not run again"
rm -f "$TREE/.git/rd-verified-ci"

# The release workflows beside ci.yml (owner, 2026-10-06, RD-1120-07): dispatched on the
# candidate's branch, waited for with it, recorded on green; a red one holds the tag. The gh here
# answers `run list` from $FAKE/runs; the export commits into a scratch clone of a bare repository.
export FAKE="$SCRATCH/fake" RD_PUBLIC_DIR="$SCRATCH/public" RD_PUBLIC_REPO=owner/repo RD_PUBLIC_CI_POLL=0
mkdir -p "$FAKE" "$SCRATCH/gh-bin"
cat > "$SCRATCH/gh-bin/gh" <<'EOF'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/gh.calls"
case "$1 $2" in
    "auth status"|"workflow run") exit 0 ;;
    "run list") cat "$FAKE/runs" ;;
    "run view") [[ "$*" == *"--json jobs"* ]] || grep "^$3 " "$FAKE/runs" ;;
    *) exit 1 ;;
esac
EOF
chmod +x "$SCRATCH/gh-bin/gh"
cat > "$TREE/scripts/export-public.sh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
branch="$(sed -n 's/.*--branch \([^ ]*\).*/\1/p' <<< "$*")"
git -C "$RD_PUBLIC_DIR" checkout -q -B "$branch"
git -C "$RD_PUBLIC_DIR" commit -q --allow-empty -m export
git -C "$RD_PUBLIC_DIR" push -q --force origin "$branch"
git -C "$RD_PUBLIC_DIR" checkout -q main
EOF
chmod +x "$TREE/scripts/export-public.sh"
git init -q --bare -b main "$SCRATCH/public.git"
git clone -q "$SCRATCH/public.git" "$RD_PUBLIC_DIR" 2> /dev/null
git -C "$RD_PUBLIC_DIR" commit -q --allow-empty -m main
git -C "$RD_PUBLIC_DIR" push -q origin main
public_ci_case() {
    rm -f "$FAKE/gh.calls"
    run_step_case "PATH='$SCRATCH/gh-bin':\$PATH step_public_ci"
}

printf '%s %s 2026-09-28T00:00:00+00:00\n' ubuntu-24.04 "$tree" windows-2025 "$tree" > "$TREE/.git/rd-verified-ci"
printf '%s\n' "1 completed success https://example.invalid/runs/1 CI" \
    "2 completed success https://example.invalid/runs/2 E2E" > "$FAKE/runs"
public_ci_case
expect_status "macOS and the release workflows, green: passes" 0
expect_true "ci.yml for macOS alone, without the once-per-run jobs Linux and Windows passed" \
    'grep -qxF "workflow run ci.yml --repo owner/repo --ref ci/9.9.9 -f platforms=[\"macos-15\"] -f jobs=[]" "$FAKE/gh.calls"'
expect "every release workflow dispatched on the candidate's branch" \
    "e2e.yml installers.yml recovery.yml self-update.yml" \
    "$(sed -n 's/^workflow run \([a-z0-9-]*\.yml\) --repo owner\/repo --ref ci\/9.9.9$/\1/p' "$FAKE/gh.calls" | sort | paste -sd' ')"
expect "macOS and the four workflows recorded" \
    "e2e.yml installers.yml macos-15 recovery.yml self-update.yml" \
    "$(awk -v tree="$tree" 'NR > 2 && $2 == tree { print $1 }' "$TREE/.git/rd-verified-ci" | sort | paste -sd' ')"

public_ci_case
expect_status "the same content again: passes" 0
expect_true "without asking GitHub" '[[ ! -f "$FAKE/gh.calls" ]]'

sed -i '/^e2e.yml /d' "$TREE/.git/rd-verified-ci"
echo "3 completed failure https://example.invalid/runs/3 E2E" > "$FAKE/runs"
public_ci_case
expect_status "a red release workflow holds the tag" 1
expect_output "saying so" "the tag is not made while the public CI is not green"
expect_true "ci.yml is not dispatched for platforms green on record" '! grep -q "^workflow run ci.yml" "$FAKE/gh.calls"'
expect_true "only the workflow not yet green is" \
    'grep -qx "workflow run e2e.yml --repo owner/repo --ref ci/9.9.9" "$FAKE/gh.calls" && [[ $(grep -c "^workflow run" "$FAKE/gh.calls") -eq 1 ]]'
expect_true "and the red one is not recorded" '! grep -q "^e2e.yml " "$TREE/.git/rd-verified-ci"'
rm -f "$TREE/.git/rd-verified-ci" "$TREE/scripts/export-public.sh"
unset FAKE RD_PUBLIC_DIR RD_PUBLIC_REPO RD_PUBLIC_CI_POLL

# The checkout ends on the release branch, not on main (RD-160-06).
git -C "$TREE" branch -q main
git -C "$TREE" checkout -q main
run_step_case "return_to_release_branch; git rev-parse --abbrev-ref HEAD"
expect_status "from main: back on the release branch" 0
expect_output "saying so" "the checkout is back on development"
expect "the checkout is on development" "development" "$(git -C "$TREE" rev-parse --abbrev-ref HEAD)"
run_step_case "return_to_release_branch"
expect_status "on the release branch already: nothing to do" 0
expect "and nothing said" "" "$output"

# docs-gate compares the changelog with the last shipped release, the highest tag under the one
# being cut — not with what `git describe` answers on development, where the release tags on
# main's merge commits are never reachable and an older tag is.
printf '## [9.8.0]\n' > "$TREE/CHANGELOG.md"
git -C "$TREE" add CHANGELOG.md && git -C "$TREE" commit -qm "release 9.8.0" && git -C "$TREE" tag v9.8.0
printf '## [9.9.8]\n\n## [9.8.0]\n' > "$TREE/CHANGELOG.md"
git -C "$TREE" commit -qam "work towards 9.9.8"
git -C "$TREE" checkout -q main
git -C "$TREE" merge -q --no-ff -m "release 9.9.8" development && git -C "$TREE" tag v9.9.8
# A tag above the release being cut is no release it comes after.
git -C "$TREE" tag v10.0.0
git -C "$TREE" checkout -q development
expect "the scenario: git describe on development answers the older tag" "v9.8.0" \
    "$(git -C "$TREE" describe --tags --abbrev=0)"
# The release's notes for users (RD-1150-02): a section still marked as a draft stops the gate,
# through release-docs.sh --check, the source release-start.sh shares (RD-1300-04).
cp "$ROOT/scripts/release-notes.sh" "$ROOT/scripts/release-docs.sh" "$TREE/scripts/"
printf '# Release notes\n\n## 9.9.9\n\n<!-- draft -->\n\n- Something new.\n' > "$TREE/RELEASE-NOTES.md"
run_step_case "RD_WIKI_SRC='$SCRATCH/no-wiki' step_docs_gate"
expect_output "docs-gate: the previous release is the highest tag under this one" "previous version: 9.9.8"
expect_output "docs-gate: a changelog unchanged since that release is refused" \
    "CHANGELOG.md is unchanged since v9.9.8"
expect_output "docs-gate: the release's notes for users must be finished" \
    "the section 9.9.9 is still a draft"
expect_output "docs-gate: the release's changelog section is refused without its heading" \
    "CHANGELOG.md has no '## [9.9.9] - YYYY-MM-DD' section: run scripts/release-docs.sh 9.9.9"
rm "$TREE/RELEASE-NOTES.md" "$TREE/scripts/release-notes.sh" "$TREE/scripts/release-docs.sh"

# A pre-release, X.Y.Z-beta.N and no other form (owner, 2026-09-30): not merged into main, so
# neither run nor required by the gate; pushed without main; published by the export alone.
run_status bash "$TREE/scripts/release-pipeline.sh" 9.9.9-rc.1 --plan
expect_status "a pre-release other than a beta: refused" 2
expect_output "naming the forms" "X.Y.Z-beta.N for a pre-release"
run_status bash "$TREE/scripts/release-pipeline.sh" 9.9.9-beta.1 --plan
expect_status "a beta is a release version" 0
expect_output "--plan says it is a pre-release" "release 9.9.9-beta.1 (pre-release)"
expect_output "--plan skips merge-main for it" "  - merge-main (skipped: a pre-release is not merged into main)"
expect_output "--plan prepares the export only" "  - prepare-public (the public export only: no wiki, no website)"

pipeline_beta() {
    # shellcheck disable=SC1091  # the scratch copy
    RELEASE_PIPELINE_LIB=1 source "$TREE/scripts/release-pipeline.sh" 9.9.9-beta.1
}
beta_case() {
    run_status bash -c "$(declare -f pipeline_beta record_all); TREE='$TREE'
        LOG='$TREE/artifacts/release-evidence-9.9.9-beta.1.log'; pipeline_beta; $1"
}
beta_case "record_all; step_evidence_gate"
expect_status "the gate of a beta passes without a merge-main record" 0
expect_true "and never asks for one" '! grep -qF "merge-main" <<< "$output"'
gate_with "sed -i '/id=merge-main /d' \"\$LOG\""
expect_status "the gate of a stable release still requires merge-main" 1
expect_output "naming it" "merge-main         NO EVIDENCE"

# A green about another tree is no evidence for the tag (RD-1620-21): the local check's and the
# public CI's markers have to name the tree the checkout has, or one a step does not read apart from.
gate_with "mkdir -p '$TREE/crates'; echo x > '$TREE/crates/a.rs'"
rm -rf "$TREE/crates"
expect_status "a clippy green of a tree before a change under crates/: refused" 1
expect_output "saying so" "clippy             green for another tree"
expect_output "while the web half, which does not read it, stands" "web                exit=0, 12 bytes"

# The three publishing scripts as stubs that note their call.
for stub in export-public export-wiki update-website; do
    printf '#!/usr/bin/env bash\necho "%s $*" >> "%s/published"\n' "$stub" "$SCRATCH" > "$TREE/scripts/$stub.sh"
    chmod +x "$TREE/scripts/$stub.sh"
done
# The list of refs is scripts/tests/release-chain.sh's subject.
beta_case "rd_refs_prepare() { : > \"\$(rd_refs_file)\"; }; step_prepare_public"
expect_status "prepare-public of a beta passes" 0
expect "and runs the public export alone" "export-public 9.9.9-beta.1" "$(cat "$SCRATCH/published")"
rm -f "$SCRATCH/published"
run_step_case "rd_refs_prepare() { : > \"\$(rd_refs_file)\"; }; step_prepare_public"
expect "a stable release prepares all three, none with --push" \
    "export-public 9.9.9 export-wiki 9.9.9 update-website 9.9.9" "$(tr '\n' ' ' < "$SCRATCH/published" | sed 's/ $//')"

# step_preflight runs check.sh --preflight, and red stops the release before it builds anything
# (RD-1120-06, audit A2). The tools it asks for and pgrep are stand-ins; check.sh is one that
# notes its call and fails while $SCRATCH/preflight-red exists.
mkdir -p "$SCRATCH/tools"
for tool in cargo cargo-nextest node pnpm python3 zip; do
    printf '#!/usr/bin/env bash\necho "%s 0.0.0"\n' "$tool" > "$SCRATCH/tools/$tool"
    chmod +x "$SCRATCH/tools/$tool"
done
# pgrep and ps answer from $SCRATCH/procs, `<pid> <name> <command line>` per line: pgrep -x by the
# name, ps -o args= -p by the pid.
cat > "$SCRATCH/tools/pgrep" <<EOF
#!/usr/bin/env bash
[[ "\$1" == -x ]] || { echo "pgrep \$*: only -x" >&2; exit 2; }
awk -v name="\$2" '\$2 == name { print \$1; found = 1 } END { exit !found }' "$SCRATCH/procs"
EOF
cat > "$SCRATCH/tools/ps" <<EOF
#!/usr/bin/env bash
awk -v pid="\$4" '\$1 == pid { \$1 = ""; \$2 = ""; sub(/^  /, ""); print; found = 1 } END { exit !found }' "$SCRATCH/procs"
EOF
chmod +x "$SCRATCH/tools/pgrep" "$SCRATCH/tools/ps"
: > "$SCRATCH/procs"
printf '#!/usr/bin/env bash\necho "check.sh $* layout-skip=${RD_SKIP_JOB_LAYOUT:-}" >> "%s/check.calls"\n[[ ! -f "%s/preflight-red" ]] || { echo "!! 1 stage(s) failed"; exit 1; }\necho "==> all requested checks passed"\n' \
    "$SCRATCH" "$SCRATCH" > "$TREE/scripts/check.sh"
chmod +x "$TREE/scripts/check.sh"
# RD-1280-23: the preflight holds the migration-forward baselines to the release; the stand-in
# answers --check red while $SCRATCH/baselines-behind exists.
printf '#!/usr/bin/env bash\n[[ ! -f "%s/baselines-behind" ]] || { echo "the baselines are not at $2 yet"; exit 1; }\necho "the baselines are at $2"\n' \
    "$SCRATCH" > "$TREE/scripts/migration-baselines.sh"
chmod +x "$TREE/scripts/migration-baselines.sh"
# RD-1580-15: the preflight prints the flaky tests of the public CI; the stand-in lists one, and
# fails as an unanswering GitHub does while $SCRATCH/flaky-unasked exists.
printf '#!/usr/bin/env bash\n[[ ! -f "%s/flaky-unasked" ]] || { echo "ci-flaky: not asked" >&2; exit 1; }\necho "==> flaky tests of the public CI since v9.9.8: 1 warning(s) on 1 test(s) in 3 run(s)"\n' \
    "$SCRATCH" > "$TREE/scripts/ci-flaky.sh"
chmod +x "$TREE/scripts/ci-flaky.sh"
printf 'scripts/\nartifacts/\n' >> "$TREE/.git/info/exclude"
git -C "$TREE" checkout -q development
export CARGO_TARGET_DIR="$SCRATCH/target"
# shellcheck source=../lib/verified.sh
(source "$ROOT/scripts/lib/verified.sh" && rd_record_verified "$TREE" "$(git -C "$TREE" rev-parse HEAD)")
preflight_case() {
    run_status bash -c "$(declare -f pipeline); TREE='$TREE'; pipeline; PATH='$SCRATCH/tools':\$PATH step_preflight"
}
preflight_case
expect_status "step_preflight with a green preflight: passes" 0
expect "and ran check.sh --preflight, the job layout left to the archive-jobs step" \
    "check.sh --preflight layout-skip=1" "$(cat "$SCRATCH/check.calls")"
expect_output "saying so" "preflight ok at"
expect_output "with the flaky tests of the public CI, which stop nothing" "1 warning(s) on 1 test(s)"
touch "$SCRATCH/flaky-unasked"
preflight_case
expect_status "a flaky report GitHub did not give does not stop the release" 0
expect_output "and the preflight says it went on without" "no flaky report (above); the release goes on without it"
rm -f "$SCRATCH/flaky-unasked"
touch "$SCRATCH/preflight-red"
preflight_case
expect_status "a red preflight stops the release" 1
expect_output "saying why" "the preflight is red; the release does not start"
rm -f "$SCRATCH/preflight-red"
touch "$SCRATCH/baselines-behind"
preflight_case
expect_status "migration baselines behind the release stop it" 1
expect_output "naming the step" "run scripts/migration-baselines.sh 9.9.9 and commit it before the chain"
rm -f "$SCRATCH/baselines-behind"

# PIPE-01: only a process named cargo with a building subcommand holds the release, never a shell
# that names one in its command line.
cat > "$SCRATCH/procs" <<'EOF'
11 bash bash -c cd x && cargo build -p rd-core
12 cargo cargo metadata --format-version 1
13 zsh zsh -c grep -c 'cargo test' log
EOF
preflight_case
expect_status "a shell naming cargo build and a cargo metadata: the release starts" 0
printf '%s\n' '14 cargo /home/u/.rustup/toolchains/1.99.0/bin/cargo build --locked' \
    '15 cargo cargo +1.99.0 clippy --workspace' >> "$SCRATCH/procs"
preflight_case
expect_status "a cargo build and a cargo clippy running: refused" 1
expect_output "counting both" "2 cargo job(s) already running; refusing to pile on"
expect_output "naming them" "15 cargo +1.99.0 clippy --workspace"
: > "$SCRATCH/procs"

finish_tests release-evidence
