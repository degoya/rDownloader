#!/usr/bin/env bash
#
# Two decisions of RD-140-06 against a throwaway repository:
#
#  * the boundary a scoped run diffs against (lib/scope.sh, rd_scope_boundary) — the branch point,
#    an older green, and now a green on the branch itself, which a follow-up round starts from;
#  * whether the release chain may skip its full Rust run (lib/verified.sh,
#    rd_prebump_full_green) — only for a --full green of HEAD's tree and a bump that changed
#    nothing but version lines;
#  * whether check.sh --full runs at all (rd_full_covering, rd_full_already_green, RD-160-06) — not
#    for content a --full green of any checkout on the target covers up to documentation;
#  * which GitHub platforms a tree still needs (rd_ci_covering, rd_tree_same_but_versions) — none
#    that a green covers up to documentation and version lines.
#
# Pure git and bash, no cargo: it runs in a second. check.sh runs it when scripts/lib/ or
# scripts/tests/ change, and under --full.
#
#   scripts/tests/verified-scope.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT

# shellcheck source=../lib/verified.sh
source "$ROOT/scripts/lib/verified.sh"
# shellcheck source=../lib/scope.sh
source "$ROOT/scripts/lib/scope.sh"
# shellcheck source=../lib/check-reuse.sh
source "$ROOT/scripts/lib/check-reuse.sh"

# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

repo="$SCRATCH/repo"
export CARGO_TARGET_DIR="$SCRATCH/target"
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
git init -q -b development "$repo"
cd "$repo"
commit() { printf '%s\n' "$1" > "file-$1"; git add -A; git commit -qm "$1"; git rev-parse HEAD; }

# --- the scope boundary -------------------------------------------------------------------------
c1="$(commit c1)"
c2="$(commit c2)"
git checkout -q -b other
o1="$(commit o1)"
git checkout -q development
git checkout -q -b feature
f1="$(commit f1)"
f2="$(commit f2)"

rm -rf "$CARGO_TARGET_DIR"
expect "no green: the branch point" "$c2" "$(rd_scope_boundary development "$repo")"
rd_record_verified "$repo" "$c1"
expect "a green older than the branch point: the green" "$c1" "$(rd_scope_boundary development "$repo")"
rd_record_verified "$repo" "$f1"
expect "a green on this branch: the green (a follow-up round checks the delta)" "$f1" "$(rd_scope_boundary development "$repo")"
rd_record_verified "$repo" "$f2"
expect "a green at HEAD: HEAD" "$f2" "$(rd_scope_boundary development "$repo")"
rd_record_verified "$repo" "$o1"
expect "a green HEAD does not contain: the branch point" "$c2" "$(rd_scope_boundary development "$repo")"
rd_record_verified "$repo" "0123456789abcdef0123456789abcdef01234567"
expect "a green git does not know: the branch point" "$c2" "$(rd_scope_boundary development "$repo")"
git checkout -q development
rd_record_verified "$repo" "$c1"
expect "on development itself: the last green" "$c1" "$(rd_scope_boundary development "$repo")"

# --- the release chain's pre-bump green ---------------------------------------------------------
git checkout -q -b release
mkdir -p web extension sdk/ci sdk/templates/demo
cat > Cargo.toml <<'EOF'
[workspace]
members = ["crates/*"]

[workspace.package]
version = "1.0.0"
edition = "2024"
EOF
cat > Cargo.lock <<'EOF'
[[package]]
name = "rd-core"
version = "1.0.0"

[[package]]
name = "serde"
version = "1.0.200"
EOF
printf '{\n  "name": "web",\n  "version": "1.0.0",\n  "private": true\n}\n' > web/package.json
printf '{\n  "name": "ext",\n  "version": "1.0.0"\n}\n' > extension/manifest.base.json
printf '{\n  "info": {\n    "title": "rd-api",\n    "version": "1.0.0"\n  },\n  "paths": {}\n}\n' > web/openapi.json
for workflow in plugin repository; do
    printf 'env:\n  RDOWNLOADER_VERSION: 1.0.0\n' > "sdk/ci/$workflow.yml"
done
# An SDK template: its minimum is a copy of the release (RD-1270-09), its own version is not.
printf 'version = "0.1.0"\n\n[metadata]\nmin_app_version = "1.0.0"\n' > sdk/templates/demo/manifest.toml
git add -A
git commit -qm "release base"
tree="$(git rev-parse 'HEAD^{tree}')"
bump() {
    sed -i 's/^version = "1\.0\.0"/version = "1.1.0"/' Cargo.toml Cargo.lock
    sed -i 's/"version": "1\.0\.0"/"version": "1.1.0"/' web/package.json extension/manifest.base.json web/openapi.json
    sed -i 's/RDOWNLOADER_VERSION: 1\.0\.0/RDOWNLOADER_VERSION: 1.1.0/' sdk/ci/plugin.yml sdk/ci/repository.yml
    sed -i 's/^min_app_version = "1\.0\.0"/min_app_version = "1.1.0"/' sdk/templates/demo/manifest.toml
}
reset() { git checkout -q -- . && git clean -qfd; }

rm -rf "$CARGO_TARGET_DIR"
bump
expect "a bump without any --full green: run" "" "$(rd_prebump_full_green "$repo")"
rd_record_full "$repo" rust "$tree"
expect "a bump of a tree with a --full green, the SDK templates' minimum included: skip, naming the green" "$tree" "$(rd_prebump_full_green "$repo")"
reset
expect "no bump at all: run" "" "$(rd_prebump_full_green "$repo")"
bump
sed -i 's/^edition = "2024"/edition = "2021"/' Cargo.toml
expect "a bump with another line of Cargo.toml: run" "" "$(rd_prebump_full_green "$repo")"
reset
bump
sed -i 's/version = "1\.0\.200"/version = "1.0.201"/' Cargo.lock
expect "a bump that moved a dependency in Cargo.lock: run" "" "$(rd_prebump_full_green "$repo")"
reset
bump
echo change >> file-c1
expect "a bump with another tracked file: run" "" "$(rd_prebump_full_green "$repo")"
reset
bump
echo new > untracked.txt
expect "a bump with an untracked file: run" "" "$(rd_prebump_full_green "$repo")"
reset
# A beta as set-version.sh writes it: the browser manifest takes the version without the suffix.
beta_bump() {
    sed -i 's/^version = "1\.0\.0"/version = "1.1.0-beta.1"/' Cargo.toml Cargo.lock
    sed -i 's/"version": "1\.0\.0"/"version": "1.1.0-beta.1"/' web/package.json web/openapi.json
    sed -i 's/"version": "1\.0\.0"/"version": "1.1.0"/' extension/manifest.base.json
    sed -i 's/RDOWNLOADER_VERSION: 1\.0\.0/RDOWNLOADER_VERSION: 1.1.0-beta.1/' sdk/ci/plugin.yml sdk/ci/repository.yml
    sed -i 's/^min_app_version = "1\.0\.0"/min_app_version = "1.1.0-beta.1"/' sdk/templates/demo/manifest.toml
}
beta_bump
expect "a bump to a beta, the browser manifest without the suffix: skip" "$tree" "$(rd_prebump_full_green "$repo")"
reset
bump
sed -i 's/RDOWNLOADER_VERSION: 1\.1\.0/RDOWNLOADER_VERSION: 1.5.2/' sdk/ci/plugin.yml
expect "a bump with an SDK pin at another version: run" "" "$(rd_prebump_full_green "$repo")"
reset
bump
sed -i 's/^min_app_version = "1\.1\.0"/min_app_version = "1.0.5"/' sdk/templates/demo/manifest.toml
expect "a bump with a template's minimum at another version: run" "" "$(rd_prebump_full_green "$repo")"
reset
bump
sed -i 's/^version = "0\.1\.0"/version = "0.2.0"/' sdk/templates/demo/manifest.toml
expect "a bump with another line of a template: run" "" "$(rd_prebump_full_green "$repo")"
reset
beta_bump
sed -i 's/^version = "1\.1\.0-beta\.1"/version = "1.1.0"/' Cargo.lock
expect "a beta bump with a Cargo.lock line at the bare version: run" "" "$(rd_prebump_full_green "$repo")"
reset
bump
rd_record_full "$repo" rust "$(git rev-parse 'HEAD~1^{tree}')"
expect "a --full green of another tree: run" "" "$(rd_prebump_full_green "$repo")"
rd_record_full "$repo" web "$tree"
expect "a --full green of the web half only: run" "" "$(rd_prebump_full_green "$repo")"

# The release chain commits the bump with its documents before it checks (RD-1620-21): the commit it
# started from, RD_PREBUMP_BASE, is then the state before the bump, not HEAD.
reset
before_bump="$(git rev-parse HEAD)"
rd_record_full "$repo" rust "$tree"
bump
mkdir -p docs
echo "9.9.9" > docs/feature-list.md
git add -A
git commit -qm "release"
expect "a committed bump without the base: run" "" "$(rd_prebump_full_green "$repo")"
expect "with it, documentation beside the bump: skip" "$tree" "$(RD_PREBUMP_BASE="$before_bump" rd_prebump_full_green "$repo")"
expect "a base this repository does not have counts as HEAD" "" \
    "$(RD_PREBUMP_BASE=1111111111111111111111111111111111111111 rd_prebump_full_green "$repo")"
rd_record_full "$repo" preflight "$tree"
expect "the preflight's green as well" "$tree" "$(RD_PREBUMP_BASE="$before_bump" rd_prebump_green "$repo" preflight)"
echo "notes" > RELEASE-NOTES.md
expect "but not over a document the preflight reads" "" "$(RD_PREBUMP_BASE="$before_bump" rd_prebump_green "$repo" preflight)"
echo change >> file-c1
expect "anything else beside the bump: run" "" "$(RD_PREBUMP_BASE="$before_bump" rd_prebump_full_green "$repo")"
reset
git reset -q --hard "$before_bump"

# --- a --full green covers the same content, from any checkout (RD-160-06) ---------------------
reset
green="$(git rev-parse 'HEAD^{tree}')"
rm -rf "$CARGO_TARGET_DIR"
other="$SCRATCH/integration-worktree"
rd_record_full "$other" rust "$green"
rd_record_full "$other" web "$green"
expect "another checkout's green of this very tree covers it" "$green" "$(rd_full_covering "$repo" rust "$green")"
mkdir -p docs
echo "verification note" > docs/note.md
echo "## [1.0.0]" > CHANGELOG.md
now="$(rd_worktree_tree "$repo")"
expect "a green of a tree that differs in documentation only covers it" "$green" "$(rd_full_covering "$repo" web "$now")"
set +e
full_again="$(rd_full_already_green "$repo" rust web)"
covered=$?
set -e
expect "check.sh --full is not run again for it" "0" "$covered"
expect_line() { if grep -qF -- "$2" <<< "$3"; then expect "$1" x x; else expect "$1" "$2" "$3"; fi; }
expect_line "and names the green it relies on" "rust: tree ${green:0:12}, documentation changed since" "$full_again"
expect "and records the halves for this tree, so the gates find them" "$now" "$(sed -n 's/^web //p' "$(rd_full_marker "$repo")")"
expect "the gate of the tag and the Windows package agrees" "0" "$(rd_full_gate "$repo" "the test" > /dev/null 2>&1; echo $?)"
reset
mkdir -p crates/rd-x/src
echo "change" > crates/rd-x/src/lib.rs
expect "a code change is not covered" "" "$(rd_full_covering "$repo" rust "$(rd_worktree_tree "$repo")")"
set +e
rd_full_already_green "$repo" rust > /dev/null
covered=$?
set -e
expect "and check.sh --full runs" "1" "$covered"
reset
mkdir -p crates/rd-core
echo "| point |" > crates/rd-core/recovery-matrix.md
expect "a .md a test reads is not documentation" "" "$(rd_full_covering "$repo" rust "$(rd_worktree_tree "$repo")")"
reset
rm -rf "$CARGO_TARGET_DIR"
rd_record_full "$other" rust "$green"
expect "one half recorded does not cover the other" "" "$(rd_full_covering "$repo" web "$green")"

# check.sh --full itself: with a covering green it ends before the lock, before any cargo. Only
# the skipping side is run here; the other would start the real check — should the skip ever
# break, a lock of its own that is never waited for keeps it away from the real one.
wired="$SCRATCH/wired"
git init -q -b development "$wired"
mkdir -p "$wired/scripts/lib"
cp "$ROOT/scripts/check.sh" "$wired/scripts/"
cp "$ROOT/scripts/lib/"*.sh "$wired/scripts/lib/"
git -C "$wired" add -A
git -C "$wired" commit -qm "the checked state"
rm -rf "$CARGO_TARGET_DIR"
rd_record_full "$SCRATCH/elsewhere" rust "$(git -C "$wired" rev-parse 'HEAD^{tree}')"
rd_record_full "$SCRATCH/elsewhere" web "$(git -C "$wired" rev-parse 'HEAD^{tree}')"
rd_record_full "$SCRATCH/elsewhere" preflight "$(git -C "$wired" rev-parse 'HEAD^{tree}')"
echo "note" > "$wired/NOTES.md"
set +e
wired_output="$(env -u RD_LOCK_HELD RD_LOCK_FILE="$SCRATCH/lock" RD_LOCK_WAIT=0 "$wired/scripts/check.sh" --full 2>&1)"
covered=$?
set -e
expect "check.sh --full over a covered tree: passes without running" "0" "$covered"
expect_line "saying so" "==> all requested checks passed" "$wired_output"
expect "and records the revision as verified" "$(git -C "$wired" rev-parse HEAD)" "$(rd_verified_revision "$wired")"
rm -f "$(rd_verified_marker "$wired")"
set +e
wired_output="$(env -u RD_LOCK_HELD RD_LOCK_FILE="$SCRATCH/lock" RD_LOCK_WAIT=0 "$wired/scripts/check.sh" --rust --full 2>&1)"
covered=$?
set -e
expect "check.sh --rust --full over a covered tree: passes" "0" "$covered"
expect "a half run records no verified revision" "" "$(rd_verified_revision "$wired")"
rm -rf "$CARGO_TARGET_DIR"
rd_record_full "$SCRATCH/elsewhere" windows "$(git -C "$wired" rev-parse 'HEAD^{tree}')"
set +e
wired_output="$(env -u RD_LOCK_HELD RD_LOCK_FILE="$SCRATCH/lock" RD_LOCK_WAIT=0 "$wired/scripts/check.sh" --windows 2>&1)"
covered=$?
set -e
expect "check.sh --windows over a tree its green covers up to documentation: passes" "0" "$covered"
expect_line "saying it is not run again" "(windows); it is not run again" "$wired_output"
expect "and records the Windows green for this tree" "$(rd_worktree_tree "$wired")" "$(sed -n 's/^windows //p' "$(rd_full_marker "$wired")")"
expect "a Windows green covers no half of --full" "" "$(rd_full_covering "$wired" rust "$(rd_worktree_tree "$wired")")"
mkdir -p "$wired/crates"
echo "change" > "$wired/crates/code.rs"
expect "a code change is not covered by the Windows green" "" "$(rd_full_covering "$wired" windows "$(rd_worktree_tree "$wired")")"
rm -rf "$wired/crates"
# The gate (RD-1100-13): its two halves, `clippy` and `windows`, kept the same way.
rd_record_full "$SCRATCH/elsewhere" clippy "$(git -C "$wired" rev-parse 'HEAD^{tree}')"
set +e
wired_output="$(env -u RD_LOCK_HELD RD_LOCK_FILE="$SCRATCH/lock" RD_LOCK_WAIT=0 "$wired/scripts/check.sh" --gate 2>&1)"
covered=$?
set -e
expect "check.sh --gate over a tree both its greens cover: passes" "0" "$covered"
expect_line "saying it is not run again" "(clippy windows); it is not run again" "$wired_output"
expect "and records no verified revision, which only --full's two halves do" "" "$(rd_verified_revision "$wired")"

# --- one rule of what is documentation, and what each half reads (RD-1120-06) -----------------------
expect_true "the README's pictures are inert" 'rd_inert_path .github/readme/x.png'
expect_true "and so is the owner's private material" 'rd_inert_path private/site-rules/owner-rules.json'
expect_true "documentation is" 'rd_inert_path docs/x.md && rd_inert_path crates/rd-api/README.md'
expect_true "the .md files a test reads are not" \
    '! rd_inert_path crates/rd-core/recovery-matrix.md && ! rd_inert_path crates/rd-api/mcp-coverage.md && ! rd_inert_path crates/rd-notify/placeholders.md'
expect_true "nor is a workflow" '! rd_inert_path .github/workflows/ci.yml'
expect "check.sh --defer takes a README picture for documentation" "docs" "$(rd_defer_class HEAD .github/readme/x.png)"
expect "but not a .md a test reads" "no" "$(rd_defer_class HEAD crates/rd-core/recovery-matrix.md)"
reset
rm -rf "$CARGO_TARGET_DIR"
readme_base="$(git rev-parse 'HEAD^{tree}')"
rd_record_full "$other" rust "$readme_base"
mkdir -p .github/readme
echo "png" > .github/readme/x.png
expect "a README picture changes nothing a --full green covers" "$readme_base" \
    "$(rd_full_covering "$repo" rust "$(rd_worktree_tree "$repo")")"
git add -A
git commit -qm "readme: a picture"
rd_record_ci "$repo" "$readme_base" macos-15
expect "nor what a GitHub green covers" "$readme_base" "$(rd_ci_covering "$repo" "$(git rev-parse 'HEAD^{tree}')" macos-15)"
git reset -q --hard HEAD~1
rm -f "$(rd_ci_record_file "$repo")"

# Relevance per half (audit C1): a green still covers what its half does not read.
rd_record_full "$other" windows "$readme_base"
rd_record_full "$other" web "$readme_base"
rd_record_full "$other" preflight "$readme_base"
mkdir -p web/src/api
echo "export {}" > web/src/api/schema.d.ts
echo '{"info": {"version": "1.0.0"}, "paths": {"/x": {}}}' > web/openapi.json
generated="$(rd_worktree_tree "$repo")"
expect "the generated web files: the Windows lint's green still covers the tree" "$readme_base" \
    "$(rd_full_covering "$repo" windows "$generated")"
expect "and the Rust half's" "$readme_base" "$(rd_full_covering "$repo" rust "$generated")"
expect "and the preflight's, which they are not an input of" "$readme_base" "$(rd_full_covering "$repo" preflight "$generated")"
expect "but not the web half's" "" "$(rd_full_covering "$repo" web "$generated")"
reset
mkdir -p scripts
echo "echo" > scripts/x.sh
scripts_only="$(rd_worktree_tree "$repo")"
expect "a script: the Rust and web halves still covered" "$readme_base $readme_base" \
    "$(rd_full_covering "$repo" rust "$scripts_only") $(rd_full_covering "$repo" web "$scripts_only")"
expect "the preflight not" "" "$(rd_full_covering "$repo" preflight "$scripts_only")"
expect "a check.sh --full of it runs the preflight's stages only" "1 rust web 0" \
    "$(rd_check_reuse_plan "$repo" --full > /dev/null; echo "$? ${covered_halves[*]} $preflight_covered")"
rd_check_reuse_plan "$repo" --full > /dev/null || true
run_rust=1 run_web=1
rd_check_reuse_apply
expect "with both halves off, counted as covered" "0 0 1 1" "$run_rust $run_web $covered_rust $covered_web"
expect_line "naming the green as the reason" "a recorded green covers it (tree ${readme_base:0:12}, only what rust does not read changed since)" "$rust_skip_reason"
reset
mkdir -p crates/rd-x/src
echo "fn x() {}" > crates/rd-x/src/lib.rs
expect "a Rust source: the Windows green no longer covers" "" "$(rd_full_covering "$repo" windows "$(rd_worktree_tree "$repo")")"
reset
mkdir -p .cargo
echo "[build]" > .cargo/config.toml
expect "nor after cargo's configuration changed" "" "$(rd_full_covering "$repo" clippy "$(rd_worktree_tree "$repo")")"
reset
echo "# notes" > RELEASE-NOTES.md
notes="$(rd_worktree_tree "$repo")"
expect "RELEASE-NOTES.md: the Rust half's green still covers the tree" "$readme_base" "$(rd_full_covering "$repo" rust "$notes")"
expect "the preflight's not, whose checks read it (PIPE-04)" "" "$(rd_full_covering "$repo" preflight "$notes")"
reset
expect "the documentation the preflight reads, and only that" \
    "RELEASE-NOTES.md $RD_T_CARD $RD_T_JOBS/x.md plugins/p/CHANGES.md docs/development.md" \
    "$(printf '%s\n' docs/x.md RELEASE-NOTES.md $RD_T_CARD README.md $RD_T_JOBS/x.md plugins/p/CHANGES.md \
        docs/development.md docs/roadmap.md | rd_paths_read_by preflight | paste -sd' ' -)"
expect "which no other half reads" "" \
    "$(printf '%s\n' RELEASE-NOTES.md $RD_T_CARD $RD_T_JOBS/x.md | rd_paths_read_by rust)"
expect "a .md a test reads: the Rust half reads it" "crates/rd-core/recovery-matrix.md" \
    "$(printf '%s\n' docs/x.md crates/rd-core/recovery-matrix.md | rd_paths_read_by rust)"
expect "a path the Rust test inputs map names is a Rust input" "web/src/locales/en/logs.json" \
    "$(printf '%s\n' web/src/locales/en/logs.json web/src/locales/en/ui.json | rd_paths_read_by rust)"
expect "a row with - is not" "" "$(printf '%s\n' dist/plugins/x.rdplug | rd_paths_read_by windows)"

# The release chain after a version bump (audit A5): clippy and web reuse the green of the tree
# before it, as the test step does.
rm -rf "$CARGO_TARGET_DIR"
rd_record_full "$other" clippy "$tree"
bump
expect "a bump over a clippy green of the tree before it: skip" "$tree" "$(rd_prebump_green "$repo" clippy)"
expect "no web green: run" "" "$(rd_prebump_green "$repo" web)"
rd_record_full "$other" web "$tree"
expect "a web green of the tree before it: skip" "$tree" "$(rd_prebump_green "$repo" web)"
echo "export const x = 1" > web/extra.ts
expect "a bump with another web file: run" "" "$(rd_prebump_green "$repo" web)"
reset

# --- GitHub greens per platform, up to documentation and version lines (RD-160-06) --------------
rm -f "$(rd_ci_record_file "$repo")"
expect "no record: nothing covers a platform" "" "$(rd_ci_covering "$repo" "$green" macos-15)"
rd_record_ci "$repo" "$green" ubuntu-24.04 windows-2025
expect "a recorded platform of this tree is covered" "$green" "$(rd_ci_covering "$repo" "$green" windows-2025)"
expect "an unrecorded platform is not" "" "$(rd_ci_covering "$repo" "$green" macos-15)"
bump
echo "## [1.1.0]" > CHANGELOG.md
mkdir -p docs && echo "moved" > docs/archived-job.md
git add -A
git commit -qm "chore(release): 1.1.0"
candidate="$(git rev-parse 'HEAD^{tree}')"
expect "the release candidate: bump (SDK templates' minimum included) and documentation count as the same content" "$green" "$(rd_ci_covering "$repo" "$candidate" ubuntu-24.04)"
expect "but macOS still has to run" "" "$(rd_ci_covering "$repo" "$candidate" macos-15)"
rd_record_ci "$repo" "$green" release-candidate.yml
expect "the release binaries' green covers no other tree, not even a bump (RD-1520-07)" "" \
    "$(rd_ci_covering "$repo" "$candidate" release-candidate.yml)"
rd_record_ci "$repo" "$candidate" release-candidate.yml
expect "only their own" "$candidate" "$(rd_ci_covering "$repo" "$candidate" release-candidate.yml)"
sed -i 's/version = "1\.0\.200"/version = "1.0.201"/' Cargo.lock
git commit -qam "a dependency moved"
expect "a dependency moved in Cargo.lock: not the same content" "" "$(rd_ci_covering "$repo" "$(git rev-parse 'HEAD^{tree}')" ubuntu-24.04)"
git reset -q --hard HEAD~1
echo change >> file-c1
git commit -qam "a code change"
expect "a code change: not the same content" "" "$(rd_ci_covering "$repo" "$(git rev-parse 'HEAD^{tree}')" ubuntu-24.04)"
git reset -q --hard HEAD~1
sed -i 's/^edition = "2024"/edition = "2021"/' Cargo.toml
git commit -qam "another Cargo.toml line"
expect "another line of a version file: not the same content" "" "$(rd_ci_covering "$repo" "$(git rev-parse 'HEAD^{tree}')" ubuntu-24.04)"
git reset -q --hard HEAD~1
sed -i 's/^version = "0\.1\.0"/version = "0.2.0"/' sdk/templates/demo/manifest.toml
git commit -qam "another line of a template"
expect "another line of an SDK template: not the same content" "" "$(rd_ci_covering "$repo" "$(git rev-parse 'HEAD^{tree}')" ubuntu-24.04)"
git reset -q --hard HEAD~1
if rd_is_version_file 'sdk\templates\demo\manifest.toml'; then windows=version; else windows=other; fi
expect "a template path with Windows separators is a version file" version "$windows"
if rd_is_version_file 'sdk\templates\demo\README.md'; then windows=version; else windows=other; fi
expect "another file beside it is not" other "$windows"
echo "verification note" > docs/note.md
git add -A
git commit -qm "docs: the verification note"
rd_record_ci "$repo" "$candidate" macos-15
expect "only documentation after the green: the same content" "$candidate" "$(rd_ci_covering "$repo" "$(git rev-parse 'HEAD^{tree}')" macos-15)"

# --- the release's migration baselines (RD-1560-28) -----------------------------------------------
# scripts/migration-baselines.sh writes one line in each of two files before the chain; their tests
# run locally on Linux (version-tests.list), so the candidate's tree stays covered by the
# integration tree's greens. Any other line there, any other file, or the lines without a bump: not.
suite=crates/rd-db/tests/database
mkdir -p "$suite/migration_forward"
printf '/// The table.\nconst BASELINES: &[(&str, i64)] = &[("0.9.0", 1), ("1.0.0", 2)];\n\nfn helper() {}\n' > "$suite/migration_forward.rs"
printf 'every_release_baseline! {\n    the_0_9_0_baseline_upgrades_with_its_queue_intact => "0.9.0",\n    the_1_0_0_baseline_upgrades_with_its_queue_intact => "1.0.0",\n}\n' > "$suite/migration_forward/baselines.rs"
git add -A
git commit -qm "the suite"
integration="$(git rev-parse 'HEAD^{tree}')"
rd_record_ci "$repo" "$integration" ubuntu-24.04
release_baselines() {
    sed -i 's/("0\.9\.0", 1), ("1\.0\.0", 2)/("1.0.0", 2), ("1.2.0", 2)/' "$suite/migration_forward.rs"
    sed -i '/the_0_9_0_baseline/d; s/^\(    the_1_0_0_baseline.*\)$/\1\n    the_1_2_0_baseline_upgrades_with_its_queue_intact => "1.2.0",/' \
        "$suite/migration_forward/baselines.rs"
}
covering_after() {
    git add -A
    git commit -qm "$1"
    rd_ci_covering "$repo" "$(git rev-parse 'HEAD^{tree}')" ubuntu-24.04
    git reset -q --hard HEAD~1
}
# The tree is at 1.1.0 here; the next release is 1.2.0.
bump_again() {
    sed -i 's/^version = "1\.1\.0"/version = "1.2.0"/' Cargo.toml Cargo.lock
    sed -i 's/"version": "1\.1\.0"/"version": "1.2.0"/' web/package.json extension/manifest.base.json web/openapi.json
    sed -i 's/RDOWNLOADER_VERSION: 1\.1\.0/RDOWNLOADER_VERSION: 1.2.0/' sdk/ci/plugin.yml sdk/ci/repository.yml
    sed -i 's/^min_app_version = "1\.1\.0"/min_app_version = "1.2.0"/' sdk/templates/demo/manifest.toml
}
release_baselines
bump_again
echo "## [1.2.0]" > CHANGELOG.md
expect "documentation, version lines and the two baseline files: covered" "$integration" "$(covering_after release)"
release_baselines
bump_again
echo change >> file-c1
expect "and one more changed file: not covered" "" "$(covering_after "release and a code change")"
release_baselines
bump_again
sed -i 's/^fn helper() {}$/fn helper() { let _ = 1; }/' "$suite/migration_forward.rs"
expect "another line of a baseline file: not covered" "" "$(covering_after "release and a code line")"
release_baselines
expect "the baselines without a version bump: not covered" "" "$(covering_after "baselines alone")"
while read -r own; do
    expect_true "$own is in the release's local run (version-tests.list)" \
        "grep -q '^${own//./\\.} ' '$ROOT/scripts/lib/version-tests.list'"
done < <(printf '%s\n' "${RD_CI_RELEASE_OWN_FILES[@]}")

# --- a source file moved into docs/ is not documentation ------------------------------------------
# git's rename detection names only the new path of a move: without --no-renames a source file moved
# under docs/ read as a documentation-only change and kept a green as covering the code it removed.
mkdir -p crates/moved/src
echo "fn main() {}" > crates/moved/src/main.rs
git add -A
git commit -qm "the source"
before="$(git rev-parse 'HEAD^{tree}')"
git mv crates/moved/src/main.rs docs/main.rs
git commit -qm "the source moved under docs/"
after="$(git rev-parse 'HEAD^{tree}')"
if rd_tree_docs_only "$repo" "$before" "$after"; then moved='docs-only'; else moved='code'; fi
expect "a source file moved into docs/ is not documentation only" code "$moved"
if rd_tree_unread_by "$repo" rust "$before" "$after"; then moved='unread'; else moved='read'; fi
expect "and the Rust half reads the file it lost" read "$moved"

# The working tree of a same-size rewrite in the second of the last index write (RD-1270-06): the
# entry is racily clean, and only an index copy of the same time makes git read the file. Every
# time is set, and ctime is out of the comparison, so the clock's resolution decides nothing.
racy="$SCRATCH/racy"
git init -q -b development "$racy"
git -C "$racy" config core.trustctime false
echo "pub fn old() {}" > "$racy/f.rs"
touch -d "@1700000000" "$racy/f.rs"
git -C "$racy" add f.rs
git -C "$racy" commit -qm "old"
touch -d "@1700000000" "$racy/.git/index"
echo "pub fn new() {}" > "$racy/f.rs"
touch -d "@1700000000" "$racy/f.rs"
expect "a same-size rewrite in the index's second is in the working tree" \
    "$(git -C "$racy" hash-object f.rs)" "$(git -C "$racy" rev-parse "$(rd_worktree_tree "$racy"):f.rs")"

finish_tests verified-scope
