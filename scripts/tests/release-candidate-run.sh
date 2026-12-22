#!/usr/bin/env bash
#
# scripts/release-candidate-run.sh against a stub `gh` that applies the script's own --jq to
# fixture answers (RD-1520-08): the newest green run of release-candidate.yml on exactly the
# tag's commit with all five archives is taken; a run on another commit, a red run, a run with an
# expired or missing archive, a trial of the release profile (RD-1560-30) and an API that fails
# are no candidate, and release.yml builds. Also:
# its archive list is release-binaries.yml's matrix, the release and the candidate both build with
# release-binaries.yml, and no workflow starts on a push of a `ci/` branch, whose candidate commit
# carries no `[skip ci]`.
#
#   scripts/tests/release-candidate-run.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export FAKE="$SCRATCH/fake"
mkdir -p "$FAKE" "$SCRATCH/bin"
# `gh api <endpoint> --jq <filter>`: the fixture named after the endpoint's last path part, the run
# id for an artifact list, through the filter; a missing fixture is an API error.
cat > "$SCRATCH/bin/gh" <<'EOF'
#!/usr/bin/env bash
[[ "$1" == api && "$3" == --jq ]] || { echo "fake gh: unexpected $*" >&2; exit 1; }
case "$2" in
    */workflows/release-candidate.yml/runs\?*) fixture="$FAKE/runs.json" ;;
    */actions/runs/*/artifacts\?*) id="${2#*/actions/runs/}"; fixture="$FAKE/artifacts-${id%%/*}.json" ;;
    *) echo "fake gh: unexpected endpoint $2" >&2; exit 1 ;;
esac
[[ -f "$fixture" ]] || { echo "HTTP 502" >&2; exit 1; }
jq -r "$4" "$fixture"
EOF
chmod +x "$SCRATCH/bin/gh"
export PATH="$SCRATCH/bin:$PATH"

SHA="$(printf 'a%.0s' {1..40})"
OTHER="$(printf 'b%.0s' {1..40})"
ALL=(linux-x86_64 linux-aarch64 windows-x86_64 macos-x86_64 macos-aarch64)

run() { printf '{"id":%s,"head_sha":"%s","conclusion":"%s"}' "$1" "$2" "$3"; }
runs() { local IFS=,; echo "{\"workflow_runs\":[$*]}" > "$FAKE/runs.json"; }
# artifacts <run id> <expired name>... : all five, the named ones expired.
artifacts() {
    local id="$1" name items=() expired
    shift
    for name in "${ALL[@]}"; do
        expired=false
        [[ " $* " != *" $name "* ]] || expired=true
        items+=("{\"name\":\"unpacked-rdownloader-$name\",\"expired\":$expired}")
    done
    items+=('{"name":"release-candidate-packages","expired":false}')
    local IFS=,
    echo "{\"artifacts\":[${items[*]}]}" > "$FAKE/artifacts-$id.json"
}
pick() { run_status "$ROOT/scripts/release-candidate-run.sh" degoya/rDownloader "$SHA"; }

runs "$(run 30 "$SHA" success)" "$(run 20 "$SHA" success)"
artifacts 30
artifacts 20
pick
expect_status "a green run with every archive" 0
expect_output "is taken, the newest" "run-id=30"

artifacts 30 macos-aarch64
pick
expect_output "an expired archive passes over to the next run" "run-id=20"
expect_output "naming what the first lacked" "run 30: missing or expired unpacked-rdownloader-macos-aarch64"

python3 -c "import json,sys; d=json.load(open(sys.argv[1])); d['artifacts']=[a for a in d['artifacts'] if 'windows' not in a['name']]; json.dump(d, open(sys.argv[1],'w'))" "$FAKE/artifacts-20.json"
pick
expect_status "none left: still exit 0" 0
expect_output "no candidate" "run-id="$'\n'
expect_output "and the reason" "no green run on aaaaaaaaaaaa still holds all 5 archives"

runs "$(run 40 "$OTHER" success)" "$(run 41 "$SHA" failure)"
artifacts 40
artifacts 41
pick
expect_output "a run on another commit or a red one is none" "no green release-candidate.yml run on aaaaaaaaaaaa"

runs "$(run 50 "$SHA" success)"
rm -f "$FAKE/artifacts-50.json"
pick
expect_status "an artifact list that fails" 0
expect_output "is no candidate" "run 50: its artifacts could not be read"

rm -f "$FAKE/runs.json"
pick
expect_status "a run list that fails" 0
expect_output "builds as before" "the runs of release-candidate.yml could not be read"

# A trial of the release profile (RD-1560-30) is passed over, though green and complete.
trial() { printf '{"id":%s,"head_sha":"%s","conclusion":"success","display_title":"Release candidate (trial, codegen-units 16)"}' "$1" "$2"; }
runs "$(trial 60 "$SHA")" "$(run 59 "$SHA" success)"
artifacts 60
artifacts 59
pick
expect_output "a trial run is no candidate; the run before it is" "run-id=59"
runs "$(trial 60 "$SHA")"
pick
expect_output "a trial alone: none" "no green release-candidate.yml run on aaaaaaaaaaaa"

run_status "$ROOT/scripts/release-candidate-run.sh" degoya/rDownloader v1.2.3
expect_status "a tag instead of a commit" 2

# The archive list against release-binaries.yml's matrix.
expected="$(bash -c "source <(sed -n '/^RD_CANDIDATE_ARTIFACTS=(/,/^)/p' '$ROOT/scripts/release-candidate-run.sh'); printf '%s\n' \"\${RD_CANDIDATE_ARTIFACTS[@]}\"" | sort)"
matrix="$(sed -n 's/^ *artifact: \(rdownloader-.*\)$/unpacked-\1/p' "$ROOT/.github/workflows/release-binaries.yml" | sort)"
expect "the archives the script waits for are release-binaries.yml's" "$matrix" "$expected"
for workflow in release.yml release-candidate.yml; do
    expect "$workflow builds with release-binaries.yml" "1" \
        "$(grep -c '^    uses: ./.github/workflows/release-binaries.yml$' "$ROOT/.github/workflows/$workflow")"
done
expect "release.yml compiles no binary of its own" "0" \
    "$(grep -c 'cargo build' "$ROOT/.github/workflows/release.yml")"

# Every workflow a push of any branch starts leaves ci/ branches alone.
while IFS= read -r line; do
    file="${line%%:*}"
    expect_true "$(basename "$file") ignores ci/ pushes" "[[ '$line' == *'\"!ci/**\"'* ]]"
done < <(grep -H '^    branches: \["\*\*"' "$ROOT"/.github/workflows/*.yml)

# The candidate's commit is the release's (export-public.sh --candidate): exported a second apart,
# the branch's commit and the tagged commit on main are one and the same.
REPO="$SCRATCH/repo"
mkdir -p "$REPO/scripts/lib"
cp "$ROOT/scripts/export-public.sh" "$ROOT/scripts/public-exclude.txt" "$REPO/scripts/"
cp "$ROOT/scripts/lib/"{public,release-tag}.sh "$ROOT/scripts/lib/public-links.py" "$REPO/scripts/lib/"
echo "readme" > "$REPO/README.md"
git init -q -b main "$REPO"
git -C "$REPO" config user.name Tester
git -C "$REPO" config user.email tester@example.invalid
git -C "$REPO" add -A
git -C "$REPO" commit -qm release
git init -q --bare -b main "$SCRATCH/public.git"
git clone -q "$SCRATCH/public.git" "$SCRATCH/public" 2> /dev/null
git -C "$SCRATCH/public" config --local user.name owner
git -C "$SCRATCH/public" config --local user.email owner@example.invalid
git -C "$SCRATCH/public" -c user.name=T -c user.email=t@example.invalid commit -q --allow-empty -m first
git -C "$SCRATCH/public" push -q origin main
printf '#!/bin/sh\nexit 0\n' > "$SCRATCH/gitleaks"
chmod +x "$SCRATCH/gitleaks"
export_public() {
    run_status env -u GIT_AUTHOR_NAME -u GIT_AUTHOR_EMAIL -u GIT_COMMITTER_NAME -u GIT_COMMITTER_EMAIL \
        RD_PUBLIC_DIR="$SCRATCH/public" RD_PUBLIC_REMOTE="$SCRATCH/public.git" \
        GITLEAKS="$SCRATCH/gitleaks" "$REPO/scripts/export-public.sh" 9.9.9 "$@"
}
export_public --branch ci/9.9.9 --candidate --skip-push-ci
expect_status "--candidate refuses [skip ci]" 2
export_public --branch ci/9.9.9 --candidate
expect_status "the candidate is exported" 0
candidate="$(git -C "$SCRATCH/public.git" rev-parse --verify --quiet refs/heads/ci/9.9.9 || true)"
expect "named as the release" "Release 9.9.9" "$(git -C "$SCRATCH/public.git" log -1 --format=%s "$candidate")"
sleep 1
git -C "$REPO" tag v9.9.9
export_public --push
expect_status "the release is exported" 0
expect "the tagged commit is the candidate's" "$candidate" "$(git -C "$SCRATCH/public.git" rev-parse --verify --quiet 'refs/tags/v9.9.9^{commit}' || true)"
expect "commit and tag carry the clone's identity" "owner owner owner <owner@example.invalid>" \
    "$(git -C "$SCRATCH/public.git" log -1 --format='%an %cn' "$candidate") $(git -C "$SCRATCH/public.git" for-each-ref --format='%(taggername) %(taggeremail)' refs/tags/v9.9.9)"
expect "and main's" "$candidate" "$(git -C "$SCRATCH/public.git" rev-parse refs/heads/main)"
expect_true "the release chain exports its candidate with --candidate" \
    "grep -q -- '--branch \"\$branch\" --candidate' '$ROOT/scripts/lib/release-steps-publish.sh'"

finish_tests release-candidate-run
