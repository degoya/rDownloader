#!/usr/bin/env bash
#
# The public repository keeps no branch but `main`, and no branch is ever named after Claude
# (owner, 2026-12-07). `public-ci.sh` and the release's `public-ci` step delete their `ci/<branch>`
# when the wait ends, green or red; what is left anyway — a chain that died during the wait, a
# Dependabot pull request closed without its branch, a branch pushed by hand — goes here, from
# `.github/workflows/branch-hygiene.yml` every six hours. A branch stays while a pull request is
# open on it or a workflow run on it is not finished, and for six hours after its last push, so
# a `ci/<branch>` pushed a moment before its runs are dispatched survives. A name with "claude" in
# it (any case) goes at once; a repository ruleset refuses creating one in the first place.
#
#   scripts/public-branches.sh prune <owner/repository>   # CI only: GH_TOKEN with `contents: write`
#   scripts/public-branches.sh stale < branches           # "<name> <push epoch> <open pr 0|1> <active run 0|1>" in, "<name> <why>" out
set -euo pipefail

MIN_AGE="${RD_BRANCH_MIN_AGE:-21600}"

# The branches on stdin, one "<name> <last push epoch> <open pull request> <unfinished run>"
# each; out the ones to delete, "<name> <why>". NOW (epoch) is the clock, for the tests.
stale() {
    local now="${NOW:-$(date +%s)}" name epoch pr run lower
    while read -r name epoch pr run; do
        [[ -n "$name" && "$name" != main ]] || continue
        lower="${name,,}"
        if [[ "$lower" == *claude* ]]; then
            echo "$name named after Claude"
        elif [[ "$pr" != 1 && "$run" != 1 ]] && (( now - epoch >= MIN_AGE )); then
            echo "$name no open pull request, no unfinished run, $(( (now - epoch) / 3600 )) h old"
        fi
    done
}

prune() {
    local repository="$1" name sha when epoch pr run why
    local -A open=() active=()
    while read -r name; do [[ -z "$name" ]] || open["$name"]=1; done < <(
        gh pr list --repo "$repository" --state open --limit 500 --json headRefName --jq '.[].headRefName')
    while read -r name; do [[ -z "$name" ]] || active["$name"]=1; done < <(
        gh run list --repo "$repository" --limit 500 --json status,headBranch \
            --jq '.[] | select(.status != "completed") | .headBranch')
    gh api --paginate "repos/${repository}/branches?per_page=100" --jq '.[] | "\(.name) \(.commit.sha)"' \
        | while read -r name sha; do
            [[ "$name" != main ]] || continue
            # The last push, not the commit: an export carries the exported commit's time.
            when="$(gh api "repos/${repository}/activity?ref=refs/heads/${name}&per_page=1" --jq '.[0].timestamp // empty')"
            [[ -n "$when" ]] || when="$(gh api "repos/${repository}/commits/${sha}" --jq '.commit.committer.date')"
            epoch="$(date -d "$when" +%s)"
            pr="${open[$name]:-0}"
            run="${active[$name]:-0}"
            echo "$name $epoch $pr $run"
        done | stale | while read -r name why; do
            echo "public-branches: deleting ${name} (${why})"
            gh api --method DELETE "repos/${repository}/git/refs/heads/${name}" --silent \
                || echo "::warning::public-branches: ${name} was not deleted"
        done
}

case "${1:-}" in
    prune) [[ $# -eq 2 ]] || { echo "usage: scripts/public-branches.sh prune <owner/repository>" >&2; exit 2; }
        prune "$2" ;;
    stale) [[ $# -eq 1 ]] || { echo "usage: scripts/public-branches.sh stale < branches" >&2; exit 2; }
        stale ;;
    *) echo "usage: scripts/public-branches.sh prune <owner/repository> | stale < branches" >&2; exit 2 ;;
esac
