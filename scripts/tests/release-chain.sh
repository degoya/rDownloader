#!/usr/bin/env bash
#
# The release chain from its first step to its last (RD-1620-21), run for real in a throwaway
# repository: the release is committed and merged first; the local check and the candidate on GitHub
# then run at the same time on that commit, each with evidence of its own, and the tag needs both;
# every commit is prepared before anything is pushed, and the chain halts once with the complete
# list of pushes. A --resume reads every remote and goes on only when all refs are at the prepared
# ids.
#
# release-pipeline.sh, its libraries and tag-release.sh are the real ones. check.sh, gh, the
# exports and the steps that compile are stand-ins; the remotes are bare repositories beside the
# tree. check.sh and gh wait for each other, so a chain that ran them one after the other fails.
#
#   scripts/tests/release-chain.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
export RD_NO_LOCK=1 RD_NO_SCCACHE=1 RD_LANE_POLL=0.1
export RD_PUBLIC_CI_POLL=0.1 RD_PUBLIC_CI_HEAD_START=0 RD_PUBLIC_REPO=owner/repo
unset RD_RELEASE_VERSION RD_PREBUMP_BASE RD_RELEASE_PUSH_BY RD_PUBLIC_CI_STOP

# --- the stand-ins ------------------------------------------------------------------------------

BIN="$SCRATCH/bin"
STUBS="$SCRATCH/stubs"
mkdir -p "$BIN" "$STUBS"
for tool in cargo cargo-nextest node pnpm zip; do
    printf '#!/usr/bin/env bash\necho "%s 0.0.0"\n' "$tool" > "$BIN/$tool"
done
printf '#!/usr/bin/env bash\nexit 1\n' > "$BIN/pgrep"
# gh: a dispatch is written down with the tree main stood on; `run list` answers $FAKE/runs, and
# while $FAKE/expect-local exists only once the local check has started.
cat > "$BIN/gh" <<'EOF_GH'
#!/usr/bin/env bash
case "$1 $2" in
    "auth status") exit 0 ;;
    "workflow run")
        echo "$3 $(git -C "$TREE" rev-parse 'refs/heads/main^{tree}')" >> "$FAKE/dispatched" ;;
    "run list") [[ ! -e "$FAKE/expect-local" || -e "$FAKE/local.in" ]] && cat "$FAKE/runs" ;;
    "run view")
        case "$*" in
            *"--json jobs"*) cat "$FAKE/jobs" 2> /dev/null ;; *"--json attempt"*) echo 1 ;;
            *) grep "^$3 " "$FAKE/runs" ;;
        esac ;;
    # The new attempt finds its runners when $FAKE/runs.rerun says how it ends.
    "run rerun")
        echo "$*" >> "$FAKE/reruns"
        [[ ! -e "$FAKE/runs.rerun" ]] || { : > "$FAKE/jobs"; cp "$FAKE/runs.rerun" "$FAKE/runs"; } ;;
    *) exit 1 ;;
esac
EOF_GH
# check.sh --full: waits until the candidate is dispatched, then green, recorded as the real one
# records it, or red while $FAKE/local-red exists.
cat > "$STUBS/check.sh" <<'EOF_CHECK'
#!/usr/bin/env bash
root="$(cd "$(dirname "$0")/.." && pwd)"
[[ "$*" != --preflight ]] || { echo "==> all requested checks passed"; exit 0; }
echo "$* $(git -C "$root" rev-parse 'HEAD^{tree}')" >> "$FAKE/check.calls"
touch "$FAKE/local.in"
if [[ -e "$FAKE/expect-local" ]]; then
    for _ in $(seq 300); do [[ -s "$FAKE/dispatched" ]] && break; sleep 0.1; done
    [[ -s "$FAKE/dispatched" ]] || { echo "the candidate was never dispatched beside this"; exit 1; }
    echo "local line 1, the candidate is running"
fi
[[ ! -e "$FAKE/local-red" ]] || { echo "!! 1 stage(s) failed"; exit 3; }
source "$root/scripts/lib/verified.sh"
for half in rust web clippy; do rd_record_full "$root" "$half" "$(rd_worktree_tree "$root")"; done
echo "local line 2"
EOF_CHECK
cat > "$STUBS/set-version.sh" <<'EOF_VERSION'
#!/usr/bin/env bash
cd "$(dirname "$0")/.."
[[ $# -eq 0 ]] || sed -i "s/^version = .*/version = \"$1\"/" Cargo.toml
sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml
EOF_VERSION
cat > "$STUBS/doc-facts.sh" <<'EOF_FACTS'
#!/usr/bin/env bash
cd "$(dirname "$0")/.."
[[ "${1:-}" == --check ]] || scripts/set-version.sh > docs/feature-list.md
echo "facts: ok"
EOF_FACTS
for stub in migration-baselines ci-flaky compat-check wit-reference release-docs archive-jobs \
    plugin-release-notes build-extension; do
    printf '#!/usr/bin/env bash\necho "%s: ok"\n' "$stub" > "$STUBS/$stub.sh"
done
printf '#!/usr/bin/env bash\nexit 0\n' > "$STUBS/build-plugins.sh"
# The export as export-public.sh makes it: the candidate on its branch, pushed; the release
# committed and tagged in the clone. The wiki and the website: one commit in the clone.
cat > "$STUBS/export-public.sh" <<'EOF_EXPORT'
#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
[[ " $* " != *" --push "* ]] || { echo "nothing is pushed by the export" >&2; exit 1; }
branch="$(sed -n 's/.*--branch \([^ ]*\).*/\1/p' <<< "$*")"
ref="v$1"
[[ -z "$branch" ]] || ref=HEAD
cd "$RD_PUBLIC_DIR"
[[ -z "$branch" ]] || git checkout -q -B "$branch"
git -C "$root" rev-parse "$ref^{tree}" > tree
git add tree
git commit -q --allow-empty -m "Release $1"
if [[ -n "$branch" ]]; then
    git push -q --force origin "$branch"
    git checkout -q main
else
    git tag -a "v$1" -m "Release $1"
fi
echo "exported $1"
EOF_EXPORT
cat > "$STUBS/export-wiki.sh" <<'EOF_WIKI'
#!/usr/bin/env bash
git -C "$RD_PUBLIC_WIKI_DIR" commit -q --allow-empty -m "Handbook $1" && echo "wiki $*"
EOF_WIKI
cat > "$STUBS/update-website.sh" <<'EOF_SITE'
#!/usr/bin/env bash
git -C "$RD_WEBSITE_DIR" commit -q --allow-empty -m "Release $1" && echo "site $*"
EOF_SITE
# supply-chain.sh: each call is written down with how many dispatches GitHub had seen; it ends as
# $FAKE/supply.<n> says for the nth call, else as $FAKE/supply, else clean.
cat > "$STUBS/supply-chain.sh" <<'EOF_SUPPLY'
#!/usr/bin/env bash
echo "dispatched $(cat "$FAKE/dispatched" 2> /dev/null | wc -l)" >> "$FAKE/supply.calls"
n="$(wc -l < "$FAKE/supply.calls")"
status="$(cat "$FAKE/supply.$n" 2> /dev/null || cat "$FAKE/supply" 2> /dev/null || echo 0)"
case "$status" in
    0) echo "==> supply chain clean" ;;
    1) echo "!! crate wasmtime 52.0.0: RUSTSEC-2026-0999 a flaw; fixed in >= 52.0.1" ;;
    *) echo "the database did not answer" ;;
esac
exit "$status"
EOF_SUPPLY
cp "$ROOT/scripts/release-pipeline.sh" "$ROOT/scripts/tag-release.sh" \
    "$ROOT/scripts/release-push-targets.sh" "$STUBS/"
chmod +x "$BIN"/* "$STUBS"/*.sh
export PATH="$BIN:$PATH"

# new_case <name>: a repository at 9.9.8 with the documents of 9.9.9 committed, and its remotes.
new_case() {
    CASE="$SCRATCH/$1"
    export TREE="$CASE/tree" FAKE="$CASE/fake" CARGO_TARGET_DIR="$CASE/target"
    export RD_PUBLIC_DIR="$CASE/public" RD_PUBLIC_WIKI_DIR="$CASE/wiki" RD_WEBSITE_DIR="$CASE/site"
    export RD_WIKI_SRC="$CASE/no-wiki"
    EVIDENCE="$TREE/artifacts/release-evidence-9.9.9.log"
    mkdir -p "$TREE/scripts/lib" "$TREE/docs" "$TREE/crates" "$FAKE"
    local name branch
    for name in tree public wiki site; do
        branch=main
        [[ "$name" != wiki ]] || branch=master
        git init -q --bare -b "$branch" "$CASE/$name.git"
        git init -q -b "$branch" "$CASE/$name"
        git -C "$CASE/$name" remote add origin "$CASE/$name.git"
        [[ "$name" != tree ]] || continue
        git -C "$CASE/$name" commit -q --allow-empty -m base
        git -C "$CASE/$name" push -q origin "$branch"
    done
    cp "$STUBS"/*.sh "$TREE/scripts/"
    cp "$ROOT"/scripts/lib/*.sh "$ROOT"/scripts/lib/rust-test-inputs.map "$TREE/scripts/lib/"
    printf '[workspace.package]\nversion = "9.9.8"\n' > "$TREE/Cargo.toml"
    printf '/artifacts\n/target\n' > "$TREE/.gitignore"
    echo "9.9.8" | tee "$TREE/docs/feature-list.md" "$TREE/README.md" "$TREE/docs/roadmap.md" > /dev/null
    printf '# Changelog\n\n## [9.9.8]\n' > "$TREE/CHANGELOG.md"
    echo "fn main() {}" > "$TREE/crates/a.rs"
    git -C "$TREE" add -A
    git -C "$TREE" commit -q -m "release 9.9.8"
    git -C "$TREE" tag v9.9.8
    git -C "$TREE" push -q origin main
    git -C "$TREE" checkout -q -b development
    printf '# Changelog\n\n## [9.9.9]\n\n- New.\n\n## [9.9.9-beta.1]\n\n- Beta.\n\n## [9.9.8]\n' > "$TREE/CHANGELOG.md"
    git -C "$TREE" commit -q -am "the documents of 9.9.9"
    git -C "$TREE" push -q origin development
    touch "$FAKE/expect-local"
    runs green
}
# What gh shows of the candidate.
runs() {
    case "$1" in
        green) echo "1 completed success https://example.invalid/runs/1 CI" ;;
        red) echo "1 completed failure https://example.invalid/runs/1 CI" ;;
        going) echo "1 in_progress - https://example.invalid/runs/1 CI" ;;
    esac > "$FAKE/runs"
}
chain() { run_status "$TREE/scripts/release-pipeline.sh" 9.9.9 "$@"; }
marker() { { grep "^##RD-STEP id=$1 " "$EVIDENCE" || true; } | tail -1 | sed -n "s/.* $2=\([^ ]*\).*/\1/p"; }
# Step $1's output as it stands in the evidence log.
block() { awk -v id="$1" '$1 == "=====" && $3 == id { on = 1; next } /^##RD-STEP / { on = 0 } on' "$EVIDENCE"; }
on_remote() { git -C "$CASE/$1.git" rev-parse --verify --quiet "$2" || echo none; }
# The printed push commands, as a person would paste them, and each as `<checkout> <ref>`.
commands() { sed -n 's/^    \(git -C .* push origin .*\)$/\1/p' <<< "$output"; }
command_refs() { commands | sed -E 's#^git -C .*/([a-z]+) push origin [0-9a-f]{40}:(.*)$#\1 \2#'; }

# --- both green, a person pushes ----------------------------------------------------------------

export RD_RELEASE_PUSH_BY=person
new_case person
chain --push
expect_status "local check and candidate green: the chain halts for the pushes" 75
expect_output "saying that it waits and nothing failed" "[push] halted: the chain waits for the pushes above"
tagged="$(git -C "$TREE" rev-parse 'v9.9.9^{tree}')"
expect "the local check ran once, on the tree that is tagged" "--full $tagged" "$(cat "$FAKE/check.calls")"
expect "the candidate was dispatched for that tree, every workflow" "6 $tagged" \
    "$(awk '{ print $2 }' "$FAKE/dispatched" | sort | uniq -c | sed 's/^ *//')"
expect_true "both at once: the local check saw the candidate dispatched" \
    'grep -qx "local line 1, the candidate is running" "$EVIDENCE"'
for id in test clippy web sign-plugins public-ci; do
    expect "$id: one marker, green, for the tagged tree" "1 0 $tagged" \
        "$(grep -c "^##RD-STEP id=$id " "$EVIDENCE") $(marker "$id" exit) $(marker "$id" tree)"
done
expect "the advisories asked for at the start and right before the candidate, nothing on GitHub yet" \
    "dispatched 0 dispatched 0" "$(paste -sd' ' "$FAKE/supply.calls")"
expect "the second time for the tagged tree" "0 $tagged" \
    "$(marker advisories-again exit) $(marker advisories-again tree)"
expect "no step's output stands in another step's block" "" \
    "$(awk '/^===== STEP / { if (open) print "nested " $3 " in " open; open = $3 }
            /^##RD-STEP / { sub("id=", "", $2); if ($2 != open) print $2 " closes " open; open = "" }' "$EVIDENCE")"
expect "every marker carries this run's nonce" 1 \
    "$(sed -n 's/^##RD-.* nonce=\([^ ]*\).*/\1/p' "$EVIDENCE" | sort -u | wc -l)"
expect "the marker's byte count is the step's own output" "$(block test | wc -c)" "$(marker test bytes)"
expect "and the public CI's its own" "$(block public-ci | wc -c)" "$(marker public-ci bytes)"
expect "the candidate's branch is gone from the public repository" none "$(on_remote public refs/heads/ci/9.9.9)"
expect "nothing is pushed: GitLab has no tag" none "$(on_remote tree refs/tags/v9.9.9)"
expect "nor the public repository a release" none "$(on_remote public refs/tags/v9.9.9)"
expect "the checkout is back on development" development "$(git -C "$TREE" rev-parse --abbrev-ref HEAD)"

expected_refs="tree refs/heads/main
tree refs/heads/development
tree refs/tags/v9.9.9
public refs/heads/main
public refs/tags/v9.9.9
wiki refs/heads/master
site refs/heads/main"
expect "one list with every push, in order" "$expected_refs" "$(command_refs)"
expect "each with commit, repository and the reason for its place" "7 7 7" \
    "$(grep -cE '^ *[1-7]\. .*, refs/[^ ]+ at commit [0-9a-f]{40}$' <<< "$output") $(grep -c '^    to:  /' <<< "$output") $(grep -c '^    why here: ' <<< "$output")"
expect "one halt in the whole chain" 1 "$(grep -c '^===== STEP push ' "$EVIDENCE")"

# --- the resume ---------------------------------------------------------------------------------

pushes="$(commands)"
wiki_push="$(grep '/wiki push ' <<< "$pushes")"
chain --resume
expect_status "--resume with nothing pushed: still halted, --push remembered" 75
expect "every ref is named missing or different" 7 "$(grep -cE '  (MISSING|DIFFERENT): ' <<< "$output")"

while read -r command; do
    [[ "$command" == "$wiki_push" ]] || bash -c "$command" 2> /dev/null
done <<< "$pushes"
site_pushed="$(on_remote site refs/heads/main)"
chain --resume
expect_status "--resume with the wiki not pushed: refused" 75
expect_true "naming it alone" '[[ "$(grep -E "  (MISSING|DIFFERENT): " <<< "$output")" =~ ^\ *GitHub\ wiki\ +refs/heads/master[^$'"'\\n'"']*$ ]]'
expect "and only its command" "$wiki_push" "$(commands)"
git -C "$CASE/wiki.git" update-ref -d refs/heads/master
chain --resume
expect_status "a ref the remote does not have: refused" 75
expect_output "as missing" "MISSING: the remote does not have it"

other="$(git -C "$CASE/wiki" commit-tree "HEAD^{tree}" -m "somebody else's")"
git -C "$CASE/wiki" push -q origin "$other:refs/heads/master"
chain --resume
expect_status "a ref at another commit: refused" 75
expect_output "saying what the remote has" "DIFFERENT: the remote has ${other:0:12}"
mv "$CASE/wiki.git" "$CASE/away.git"
chain --resume
expect_status "a remote that does not answer: refused" 75
expect_output "as not answered" "NOT ANSWERED: the remote could not be read"
mv "$CASE/away.git" "$CASE/wiki.git"

git -C "$CASE/wiki.git" update-ref -d refs/heads/master
bash -c "$wiki_push" 2> /dev/null
chain --resume
expect_status "every ref at its prepared commit: the chain goes on to its end" 0
expect_output "naming the count" "all 7 refs are at the prepared ids"
expect_output "as released" "9.9.9 released and pushed"
expect "the resumes pushed nothing themselves" "$site_pushed" "$(on_remote site refs/heads/main)"
expect "and ran no check again" 1 "$(wc -l < "$FAKE/check.calls")"
expect "nor the advisories, once the tag was made" 2 "$(wc -l < "$FAKE/supply.calls")"

# --- the chain pushes itself --------------------------------------------------------------------

export RD_RELEASE_PUSH_BY=chain
new_case chain
chain --push
expect_status "where the chain may push: one run to the end, no halt" 0
expect_output "every ref read back" "all 7 refs are at the prepared ids"
expect "GitLab has the tag" "$(git -C "$TREE" rev-parse v9.9.9)" "$(on_remote tree refs/tags/v9.9.9)"
expect "the website its commit" "$(git -C "$CASE/site" rev-parse HEAD)" "$(on_remote site refs/heads/main)"

new_case refused
cat > "$CASE/tree.git/hooks/pre-receive" <<'EOF_HOOK'
#!/bin/sh
while read -r _ _ ref; do [ "$ref" != refs/heads/main ] || { echo protected; exit 1; }; done
EOF_HOOK
chmod +x "$CASE/tree.git/hooks/pre-receive"
chain --push
expect_status "a remote that refuses the chain's push: the same one halt" 75
expect "with the complete list" "$expected_refs" "$(command_refs)"
expect "nothing public before the private side has it" none "$(on_remote public refs/tags/v9.9.9)"
chmod -x "$CASE/tree.git/hooks/pre-receive"
chain --resume
expect_status "allowed again: --resume pushes and ends" 0

# --- a push target away (RD-1650-02) -------------------------------------------------------------

new_case target-away
mv "$CASE/site.git" "$CASE/away.git"
chain --push
expect_status "a push target that is away: the chain ends" 1
expect_output "naming it" "website            NOT REACHABLE"
expect "as its first step, before the preflight and every build" "push-targets" \
    "$(sed -n 's/^===== STEP \([^ ]*\) .*/\1/p' "$EVIDENCE" | paste -sd' ')"
mv "$CASE/away.git" "$CASE/site.git"
chain --resume
expect_status "it is back: --resume asks again and goes on to the end" 0
expect "asked once more, not after the tag" "1 0" \
    "$(sed -n 's/^##RD-STEP id=push-targets .* exit=\([0-9]*\) .*/\1/p' "$EVIDENCE" | paste -sd' ')"

# --- the advisories (RD-1640-01) ----------------------------------------------------------------

# What the chain left on GitHub, in the public repository and of the local check: nothing.
untouched() {
    expect "$1: nothing dispatched, no candidate, no local check, no tag" "none none none none" \
        "$([[ -e "$FAKE/dispatched" ]] && echo some || echo none) $(on_remote public refs/heads/ci/9.9.9) $([[ -e "$FAKE/check.calls" ]] && echo some || echo none) $(on_remote tree refs/tags/v9.9.9)"
}
export RD_RELEASE_PUSH_BY=person
new_case advisory-open
echo 1 > "$FAKE/supply"
chain --push
expect_status "an advisory open at the start: the chain ends" 1
expect_output "naming number, package and the version that fixes it" "wasmtime 52.0.0: RUSTSEC-2026-0999 a flaw; fixed in >= 52.0.1"
expect_output "and what is done about it" "the chain stops before anything of this release goes to GitHub"
expect "before the release commit" "the documents of 9.9.9" "$(git -C "$TREE" log -1 --format=%s development)"
untouched "open at the start"

new_case advisory-silent
echo 2 > "$FAKE/supply"
chain --push
expect_status "a database that does not answer: the chain ends, with an exit of its own" 2
expect_output "for this reason, not for a finding" "the advisories could not be asked for (above): the chain stops for this reason alone"
expect_true "which it does not claim" '! grep -qF "an open finding" <<< "$output"'
untouched "database silent"

new_case advisory-overnight
echo 1 > "$FAKE/supply.2"
chain --push
expect_status "an advisory published since the start: the chain ends before the candidate" 1
expect "the first look was clean, the second not" "0 1" "$(marker advisories exit) $(marker advisories-again exit)"
untouched "open before the candidate"
rm "$FAKE/supply.2"
echo 2 > "$FAKE/supply.4"
chain --resume
expect_status "--resume on the same tree: asked again, the start's green included" 2
expect "both looks" 4 "$(wc -l < "$FAKE/supply.calls")"
untouched "silent on the resume"
chain --resume
expect_status "all clean: the next --resume reaches the pushes" 75
expect "asked twice more, before anything was dispatched" "6 dispatched 0" \
    "$(wc -l < "$FAKE/supply.calls") $(sort -u "$FAKE/supply.calls")"

# --- the local check red ------------------------------------------------------------------------

export RD_RELEASE_PUSH_BY=person
new_case local-red
touch "$FAKE/local-red"
runs going
chain --push
expect_status "the local check red: the chain ends with its exit, though GitHub is still running" 3
expect_output "the candidate is not used, said plainly" \
    "the local check is red ([test]): the candidate's run on GitHub is not used, and nothing is tagged."
expect "its own exit for each" "3 1" "$(marker test exit) $(marker public-ci exit)"
expect "the steps behind the red one did not run" "" "$(marker clippy exit)"
expect_true "the public CI's block says why it ended" 'grep -qF "the local check is red ([test])" <<< "$(block public-ci)"'
expect "no tag" "" "$(git -C "$TREE" tag --list v9.9.9)"
expect_true "nothing of the candidate is recorded" '[[ ! -s "$TREE/.git/rd-verified-ci" ]]'
expect "its branch is deleted" none "$(on_remote public refs/heads/ci/9.9.9)"
expect "the checkout is back on development" development "$(git -C "$TREE" rev-parse --abbrev-ref HEAD)"

for file in local-red local.in dispatched check.calls; do rm -f "${FAKE:?}/$file"; done
runs green
echo "fn main() { fixed() }" > "$TREE/crates/a.rs"
git -C "$TREE" commit -q -am "fix"
chain --resume
expect_status "after the fix: both run again and the chain reaches the pushes" 75
tagged="$(git -C "$TREE" rev-parse 'v9.9.9^{tree}')"
expect "the local check on the fixed tree" "--full $tagged" "$(cat "$FAKE/check.calls")"
expect "the candidate on the same" "$tagged" "$(awk '{ print $2 }' "$FAKE/dispatched" | sort -u)"
expect "the fix is in the tag" "fn main() { fixed() }" "$(git -C "$TREE" show v9.9.9:crates/a.rs)"

# A full disk leaves the step's status file empty (1.64.0): the step counts as failed, not as passed.
(
    # shellcheck disable=SC2034  # read by lane_record
    LOG="$SCRATCH/lane.log" NONCE=n VERSION=9.9.9 LANES_FAILED=() lanes_status=0
    # shellcheck source=/dev/null
    source "$ROOT/scripts/lib/release-lanes.sh"
    echo "said something" > "$LOG.test.part"
    : > "$LOG.test.part.status"
    lane_record test || true
    echo "failed: ${LANES_FAILED[*]} with $lanes_status"
) > "$SCRATCH/lane.out" 2>&1
expect "a step whose status is empty is a failed one" "failed: test with 1" "$(tail -n 1 "$SCRATCH/lane.out")"

# --- the candidate red --------------------------------------------------------------------------

new_case candidate-red
runs red
chain --push
expect_status "the candidate red: the chain ends" 1
expect_output "saying which" "the candidate is red on GitHub: nothing is tagged. The local check is green"
expect "the local check ended and keeps its greens" "0 0 0 1" \
    "$(marker test exit) $(marker clippy exit) $(marker web exit) $(marker public-ci exit)"
expect "no tag" "" "$(git -C "$TREE" tag --list v9.9.9)"

# A documentation fix: nothing the local check reads, but another tree for the candidate's binaries.
for file in expect-local dispatched; do rm -f "${FAKE:?}/$file"; done
runs green
candidate="$(git -C "$TREE" rev-parse 'main^{tree}')"
printf '%s %s 2026-12-22T00:00:00+00:00\n' release-candidate.yml "$candidate" ubuntu-24.04 "$candidate" \
    > "$TREE/.git/rd-verified-ci"
echo "more" >> "$TREE/README.md"
git -C "$TREE" commit -q -am "docs"
chain --resume
expect_status "a documentation fix: --resume reaches the pushes" 75
expect "without the local check again (step_reads)" 1 "$(wc -l < "$FAKE/check.calls")"
expect_output "its steps stand" "[test] already green in this run"
expect "but both looks at the advisories again" 4 "$(wc -l < "$FAKE/supply.calls")"
expect_true "a platform green on record is not dispatched again" \
    'grep -qF "ubuntu-24.04: green already for tree" <<< "$(block public-ci)"'
expect_true "release-candidate.yml is (RD_CI_EXACT_ITEMS)" 'grep -q "^release-candidate.yml " "$FAKE/dispatched"'

# --- a job without a runner (RD-1670-04) --------------------------------------------------------

export RD_PUBLIC_CI_RERUNS=2 RD_PUBLIC_CI_RERUN_PAUSE=0
no_runner() {
    echo "1 completed cancelled https://example.invalid/runs/1 CI" > "$FAKE/runs"
    echo "completed no-runner https://example.invalid/jobs/1 rust (macos-15)" > "$FAKE/jobs"
}
new_case no-runner-heals; no_runner
echo "1 completed success https://example.invalid/runs/1 CI" > "$FAKE/runs.rerun"
chain --push
expect_status "no runner, then green: the chain reaches the pushes by itself" 75
expect "after one rerun, the green recorded" "1 1" \
    "$(wc -l < "$FAKE/reruns") $(grep -c '^macos-15 ' "$TREE/.git/rd-verified-ci")"

new_case no-runner; no_runner
chain --push
expect_status "never a runner: the chain ends with an exit of its own" 69
reason="GitHub gave the candidate no runner: nothing failed there, and nothing is tagged."
expect_output "with that as the reason" "$reason"
expect_true "not a red candidate" '! grep -qE "is red|fix it" <<< "$output"'
expect "in the evidence too, and no tag" "69 " "$(marker public-ci exit) $(git -C "$TREE" tag --list v9.9.9)"
chain --resume
expect_status "still none on --resume, public-ci alone: the same" 69
expect_output "with the same reason" "$reason"
unset RD_PUBLIC_CI_RERUNS RD_PUBLIC_CI_RERUN_PAUSE

# --- no tag without either green ----------------------------------------------------------------

new_case gate
# Every record the gate asks for, but step $1's.
gate_without() {
    run_status bash -c "cd '$TREE'; RELEASE_PIPELINE_LIB=1 source scripts/release-pipeline.sh 9.9.9 --push > /dev/null
        for id in \"\${GATE_REQUIRES[@]}\"; do
            [[ \$id == '$1' ]] || run_step \"\$id\" echo fine > /dev/null
        done
        step_evidence_gate"
}
gate_without nothing
expect_status "the gate with every record passes" 0
for id in test public-ci; do
    gate_without "$id"
    expect_status "the gate without $id refuses the tag" 1
    expect_true "naming it" "grep -qE '^  $id +NO EVIDENCE' <<< \"\$output\""
done
"$TREE/scripts/set-version.sh" 9.9.9 > /dev/null
git -C "$TREE" commit -q -am bump
printf 'release-candidate.yml %s 2026-12-22T00:00:00+00:00\n' "$(git -C "$TREE" rev-parse 'HEAD^{tree}')" \
    > "$TREE/.git/rd-verified-ci"
run_status "$TREE/scripts/tag-release.sh" 9.9.9
expect_status "tag-release.sh with the candidate green and no local --full green: refused" 1
expect_output "naming what is missing" "needs a scripts/check.sh --full green on exactly this content"

# --- a pre-release ------------------------------------------------------------------------------

new_case beta
run_status "$TREE/scripts/release-pipeline.sh" 9.9.9-beta.1 --push
expect_status "a beta halts once as well" 75
expect "for development, the tag and the public export: no main, no wiki, no website" \
    "tree refs/heads/development
tree refs/tags/v9.9.9-beta.1
public refs/heads/main
public refs/tags/v9.9.9-beta.1" "$(command_refs)"

finish_tests release-chain
