#!/usr/bin/env bash
#
# check.sh --full's lint when no lint per crate reaches the last clippy green (RD-1590-09): after a
# change to Cargo.lock or a manifest it lints the whole workspace as --clippy-all does and records
# the `clippy` half; after another wide change it skips, and the skip is named again above the
# closing line. Before, both skipped: the 1.58.0 dependency MR's --full linted nothing, and rustls
# 0.23.49's deprecations surfaced only in the release chain's clippy step.
#
# Pure git and bash: cargo is a stand-in that writes down what it was asked.
#
#   scripts/tests/full-lint-dependencies.sh
set -euo pipefail

SCRIPTS_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT

# shellcheck source=../lib/verified.sh
source "$SCRIPTS_ROOT/scripts/lib/verified.sh"
# shellcheck source=../lib/scope.sh
source "$SCRIPTS_ROOT/scripts/lib/scope.sh"
# shellcheck source=../lib/crate-graph.sh
source "$SCRIPTS_ROOT/scripts/lib/crate-graph.sh"
# shellcheck source=../lib/lint.sh
source "$SCRIPTS_ROOT/scripts/lib/lint.sh"
# shellcheck source=lib/expect.sh
source "$SCRIPTS_ROOT/scripts/tests/lib/expect.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
unset CLIPPY_JOBS

# cargo: each call one line in the log, the exit status FAKE_CARGO_EXIT (default 0).
mkdir -p "$SCRATCH/bin"
CARGO_LOG="$SCRATCH/cargo.log"
cat > "$SCRATCH/bin/cargo" << EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "$CARGO_LOG"
exit "\${FAKE_CARGO_EXIT:-0}"
EOF
chmod +x "$SCRATCH/bin/cargo"
export PATH="$SCRATCH/bin:$PATH"
cargo_calls() { cat "$CARGO_LOG" 2> /dev/null || true; }

# check.sh's stage helpers, as far as rd_lint_full uses them.
failed_stages=()
skipped=()
stage_name=""
step() { stage_name="$*"; echo "==> $*"; }
skip() { skipped+=("$1 — $2"); }
attempt() { "$@" || failed_stages+=("$stage_name"); }

# A workspace in the repository's shape: rd-api builds on rd-files, rd-db on nothing.
repo="$SCRATCH/repo"
git init -q -b development "$repo"
cd "$repo"
ROOT="$repo"
JOBS=2
cat > Cargo.toml << 'EOF'
[workspace]
members = ["crates/*"]
exclude = ["sdk"]

[workspace.package]
version = "1.0.0"
edition = "2024"
EOF
printf '[[package]]\nname = "rustls"\nversion = "0.23.48"\n' > Cargo.lock
crate() {
    mkdir -p "crates/$1/src"
    printf '[package]\nname = "%s"\nversion.workspace = true\n\n[dependencies]\n%s' "$1" "${2:-}" > "crates/$1/Cargo.toml"
    echo "pub fn f() {}" > "crates/$1/src/lib.rs"
}
crate rd-files
crate rd-db
crate rd-api 'rd-files = { path = "../rd-files" }
'
mkdir -p crates/rd-api/tests/queue crates/rd-api/tests/common
echo "mod common;" > crates/rd-api/tests/queue/main.rs
echo "pub fn helper() {}" > crates/rd-api/tests/common/mod.rs
git add -A
git commit -qm "the integration gate's tree"
gate="$(git rev-parse 'HEAD^{tree}')"

# Each case from the gate's tree, with a target of its own that holds only the gate's green.
targets=0
from_gate() {
    git checkout -q --detach "$(git commit-tree "$gate" -m gate)"
    targets=$((targets + 1))
    export CARGO_TARGET_DIR="$SCRATCH/target-$targets"
    [[ "${1:-}" == --no-green ]] || rd_record_full "$SCRATCH/integration" clippy "$gate"
    failed_stages=() skipped=() rd_lint_full_skipped=""
    rm -f "$CARGO_LOG"
}
commit() { git commit -qam "$1"; git rev-parse 'HEAD^{tree}'; }
workspace_lint="clippy --workspace --all-targets --all-features --keep-going -j 4 -- -D warnings"
skip_note="==> clippy not run: no recorded clippy green is within reach of a lint per crate, and Cargo.lock and the manifests did not change since the newest (or none is recorded); scripts/check.sh --clippy-all lints the workspace"

# --- Cargo.lock alone: the workspace -------------------------------------------------------------
from_gate
sed -i 's/0\.23\.48/0.23.49/' Cargo.lock
tree="$(commit "cargo update")"
expect "the lock file is out of reach of a lint per crate" "" "$(rd_lint_bridge_plan "$repo" "$tree")"
expect "  and differs from the newest clippy green" "$gate" "$(rd_lint_dependencies_changed "$repo" "$tree")"
run_status rd_lint_full "$tree"
expect_status "the --full lint passes" 0
expect_output "  says why it lints the workspace" \
    "==> the Linux lint over the workspace: Cargo.lock or a manifest changed since the clippy green of tree ${gate:0:12}"
expect "  lints the workspace as --clippy-all does" "$workspace_lint" "$(cargo_calls)"
expect "  records clippy for the tree" "$tree" "$(rd_full_covering "$repo" clippy "$tree")"
rd_lint_full "$tree" > /dev/null
expect "  skips nothing, and the closing lines say nothing" "0 " "${#skipped[@]} $(rd_lint_closing_note)"

# A new deprecation: the stage fails and nothing is recorded.
from_gate
sed -i 's/0\.23\.48/0.23.49/' Cargo.lock
tree="$(commit "cargo update")"
FAKE_CARGO_EXIT=101 rd_lint_full "$tree" > /dev/null
expect "a red workspace lint fails its stage" "1" "${#failed_stages[@]}"
expect "  and records nothing" "" "$(rd_full_covering "$repo" clippy "$tree")"

# --- a member's manifest: the workspace too ------------------------------------------------------
from_gate
printf 'rustls = "0.23"\n' >> crates/rd-db/Cargo.toml
tree="$(commit "rd-db takes rustls")"
rd_lint_full "$tree" > /dev/null
expect "a member's manifest: the workspace" "$workspace_lint" "$(cargo_calls)"

# --- another wide path: the skip, named above the closing line -----------------------------------
from_gate
echo "pub fn g() {}" >> crates/rd-files/src/lib.rs
tree="$(commit "rd-files, which rd-api builds on")"
expect "a library rd-api builds on: out of reach" "" "$(rd_lint_bridge_plan "$repo" "$tree")"
rd_lint_full "$tree" > /dev/null
expect "  no cargo" "" "$(cargo_calls)"
expect "  a skip" "1" "${#skipped[@]}"
expect "  named above the closing line" "$skip_note" "$(rd_lint_closing_note)"
expect "  and nothing recorded" "" "$(rd_full_covering "$repo" clippy "$tree")"

from_gate
echo "// shared" >> crates/rd-api/tests/common/mod.rs
tree="$(commit "rd-api's shared test code")"
rd_lint_full "$tree" > /dev/null
expect "rd-api's shared test code: a skip, no cargo" "1 " "${#skipped[@]} $(cargo_calls)"

# --- no clippy green on record: nothing to compare the lock file with, the skip ------------------
from_gate --no-green
sed -i 's/0\.23\.48/0.23.49/' Cargo.lock
tree="$(commit "cargo update")"
rd_lint_full "$tree" > /dev/null
expect "no green recorded: a skip, no cargo" "1 " "${#skipped[@]} $(cargo_calls)"
expect "  named above the closing line" "$skip_note" "$(rd_lint_closing_note)"

# --- check.sh: the note right above its closing line, which stays as it is -----------------------
expect "check.sh ends with the note and the unchanged closing line" \
    $'rd_lint_closing_note\necho "==> all requested checks passed"' "$(tail -n 2 "$SCRIPTS_ROOT/scripts/check.sh")"

finish_tests "full lint after a dependency change"
