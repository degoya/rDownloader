#!/usr/bin/env bash
#
# The flaky tests of the public CI since the last release, as a list (RD-1580-15). The `ci`
# profile repeats a red test once; one that then passes keeps its run green, and
# scripts/lib/junit-flaky.py hangs a warning on the run — where nobody looks: in the 60 days to
# 2026-12-12 that was 22 warnings on seven tests, three of which were flaky for seven weeks
# before anybody read one. This reads them back: every run of ci.yml since the newest `v*` tag
# here, the annotations of its `rust (<image>)` jobs, one line per test with its count, its
# platforms and its first and last day.
#
#   scripts/ci-flaky.sh                      # since the newest release tag of this checkout
#   scripts/ci-flaky.sh --since 2026-10-13   # since a day
#
# A report, never a gate: the release preflight prints it and goes on whatever it says
# (scripts/lib/release-steps-build.sh). Exit 0 with the list, also an empty one; 1 when GitHub
# could not be asked, with the reason; 2 for a wrong call. The numbers are a lower bound: GitHub
# keeps a job's annotations only up to a limit.
#
# Reads only. Needs `gh` signed in to github.com (or GH_TOKEN), `actions: read` and
# `checks: read`; one request per run and one per `rust` job. RD_PUBLIC_REPO names another
# repository.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO="${RD_PUBLIC_REPO:-degoya/rDownloader}"

since="" label=""
case "$#:${1:-}" in
    0:) ;;
    2:--since)
        [[ "$2" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || { echo "--since takes a day, YYYY-MM-DD" >&2; exit 2; }
        since="$2" label="$2" ;;
    *) echo "usage: scripts/ci-flaky.sh [--since YYYY-MM-DD]" >&2; exit 2 ;;
esac
if [[ -z "$since" ]]; then
    read -r tag since < <(git -C "$ROOT" for-each-ref --sort=-creatordate --count=1 \
        --format='%(refname:short) %(creatordate:short)' 'refs/tags/v*') || true
    [[ -n "${since:-}" ]] || { echo "ci-flaky: no release tag here; name a day with --since" >&2; exit 1; }
    label="$tag ($since)"
fi

command -v gh > /dev/null || { echo "ci-flaky: not asked, gh is not installed" >&2; exit 1; }
runs="$(gh api --paginate "repos/$REPO/actions/workflows/ci.yml/runs?created=%3E%3D$since&per_page=100" \
    --jq '.workflow_runs[] | "\(.id) \(.created_at[0:10])"' 2> /dev/null)" \
    || { echo "ci-flaky: not asked, GitHub did not list the runs of $REPO (gh auth status)" >&2; exit 1; }

# One line per warning: `<day> <run> <message>`. A run or a job GitHub does not answer for is
# counted and named at the end; the list is then short of it, and says so.
warnings="" unread=0 count=0
while read -r run day; do
    [[ -n "$run" ]] || continue
    count=$((count + 1))
    jobs="$(gh api "repos/$REPO/actions/runs/$run/jobs?per_page=100" \
        --jq '.jobs[] | select(.name | startswith("rust (")) | .id' 2> /dev/null)" \
        || { unread=$((unread + 1)); continue; }
    for job in $jobs; do
        found="$(gh api "repos/$REPO/check-runs/$job/annotations?per_page=100" \
            --jq '.[] | select(.annotation_level == "warning" and ((.title // "") | startswith("Flaky test"))) | .message' \
            2> /dev/null)" || { unread=$((unread + 1)); continue; }
        while IFS= read -r message; do
            [[ -z "$message" ]] || warnings+="$day $run $message"$'\n'
        done <<< "$found"
    done
done <<< "$runs"

python3 "$ROOT/scripts/lib/ci-flaky.py" "$label" "$count" "$unread" <<< "$warnings"
