#!/usr/bin/env bash
#
# Asks every place a release pushes to, before anything is built, whether it is there and would take
# the push (RD-1650-02). Nothing is pushed: `git ls-remote` reads, `git push --dry-run` opens the
# connection for writing, compares the refs and sends none. Until 1.65 a remote that was away or
# an account without the right to write showed itself hours later, at the candidate's export or at
# the last step. release-start.sh runs this before the web build, release-pipeline.sh as its first
# step `push-targets`, also on every --resume until the tag is made.
#
# What is asked, all of it even after a finding:
#
#   GitLab             main, development and the tag of the release, from this checkout: a branch
#                      that is behind the remote, or a tag the remote already has elsewhere
#   GitHub repository  the right to write, with a branch name nothing uses: the export brings its
#                      own clone up to date later, so the clone's refs say nothing yet
#   GitHub wiki        the same
#   website            its branch, from its checkout, which no script brings up to date
#
# A pre-release leaves out main, the wiki and the website. A clone that is not there yet is made by
# the export; its remote is only read. Where a person pushes (RD_RELEASE_PUSH_BY=person,
# lib/release-refs.sh) the refs of the release are only read too, but for the GitHub repository,
# where the chain itself pushes the candidate.
#
# What it cannot see: the rules of a protected branch, which a server applies to a real push only.
# There the chain halts with the list of pushes, as before.
#
# Credentials are git's own business: the configured helper or ssh answers, this script reads none,
# never asks on a terminal, and prints an address without the user or token it may carry.
#
# Usage:
#   scripts/release-push-targets.sh <X.Y.Z | X.Y.Z-beta.N>
#
# Exit: 0 every target answered and would take the push, 1 one did not (each is named), 2 usage.
# Environment: RELEASE_BRANCH, MAIN_BRANCH, RD_RELEASE_PUSH_BY, RD_PUBLIC_DIR, RD_PUBLIC_REMOTE,
#   RD_PUBLIC_WIKI_DIR, RD_PUBLIC_WIKI_REMOTE, RD_WEBSITE_DIR, RD_WEBSITE_BRANCH as the chain reads
#   them; RD_PUSH_TARGET_TIMEOUT (60), the seconds one question may take.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=lib/machine.sh
source "$ROOT/scripts/lib/machine.sh"
# shellcheck source=lib/release-tag.sh
source "$ROOT/scripts/lib/release-tag.sh"
# shellcheck source=lib/release-refs.sh
source "$ROOT/scripts/lib/release-refs.sh"

VERSION="${1:-}"
if [[ $# -ne 1 ]] || ! rd_release_version "$VERSION"; then
    echo "usage: scripts/release-push-targets.sh <X.Y.Z | X.Y.Z-beta.N>" >&2
    exit 2
fi
push_by="$(rd_refs_push_by)" || exit 2
RELEASE_BRANCH="${RELEASE_BRANCH:-development}"
MAIN_BRANCH="${MAIN_BRANCH:-main}"
# A branch name for asking alone; --dry-run never creates it.
PROBE="HEAD:refs/heads/rd-push-probe"
failed=0

# git against a remote: bounded in time, never a question on a terminal, no address with a user
# or token in what it prints.
ask() {
    GIT_TERMINAL_PROMPT=0 timeout "${RD_PUSH_TARGET_TIMEOUT:-60}" git "$@" < /dev/null 2>&1 \
        | sed -E 's#([a-z+]+://)[^@/[:space:]]*@#\1#g'
}

finding() {
    printf '  %-18s %s\n' "$1" "$2"
    [[ -z "${3:-}" ]] || sed 's/^/      /' <<< "$3"
    failed=1
}

# reads <name> <checkout> <remote>: whether the remote answers.
reads() {
    local answer status=0
    answer="$(ask -C "$2" ls-remote --heads "$3")" || status=$?
    [[ "$status" -ne 124 ]] || answer="no answer within ${RD_PUSH_TARGET_TIMEOUT:-60} s"
    [[ "$status" -eq 0 ]] || { finding "$1" "NOT REACHABLE" "$answer"; return 1; }
}

# takes <name> <checkout> <refspec>...: whether origin answers and would take the refs. --no-verify
# leaves out a local pre-push hook: the question is the remote's.
takes() {
    local name="$1" dir="$2" answer status=0
    shift 2
    reads "$name" "$dir" origin || return 0
    answer="$(ask -C "$dir" push --dry-run --no-verify origin "$@")" || status=$?
    [[ "$status" -ne 124 ]] || answer="no answer within ${RD_PUSH_TARGET_TIMEOUT:-60} s"
    if [[ "$status" -eq 0 ]]; then
        printf '  %-18s ok, would take the push\n' "$name"
    else
        finding "$name" "WOULD NOT TAKE THE PUSH" "$answer"
    fi
}

# only_reads <name> <checkout> <remote> <why no more is asked>
only_reads() {
    ! reads "$1" "$2" "$3" || printf '  %-18s ok, answers; %s\n' "$1" "$4"
}

echo "the push targets of $VERSION (nothing is pushed):"

by_person="a person pushes the release there"
if [[ "$push_by" == person ]]; then
    only_reads GitLab "$ROOT" origin "$by_person"
else
    refs=()
    rd_is_prerelease "$VERSION" || refs+=("refs/heads/$MAIN_BRANCH:refs/heads/$MAIN_BRANCH")
    refs+=("refs/heads/$RELEASE_BRANCH:refs/heads/$RELEASE_BRANCH")
    tag="refs/tags/v$VERSION"
    if git -C "$ROOT" rev-parse --verify --quiet "$tag" > /dev/null; then
        refs+=("$tag:$tag")
    else
        refs+=("HEAD:$tag")
    fi
    takes GitLab "$ROOT" "${refs[@]}"
fi

public="${RD_PUBLIC_DIR:-$HOME/projects/rDownloader-public}"
if [[ -e "$public/.git" ]]; then
    takes "GitHub repository" "$public" "$PROBE"
else
    only_reads "GitHub repository" "$ROOT" "${RD_PUBLIC_REMOTE:-git@github.com:degoya/rDownloader.git}" \
        "no clone at $public yet, the export makes it"
fi

if ! rd_is_prerelease "$VERSION"; then
    wiki="${RD_PUBLIC_WIKI_DIR:-$HOME/projects/rDownloader-public.wiki}"
    if [[ ! -e "$wiki/.git" ]]; then
        only_reads "GitHub wiki" "$ROOT" "${RD_PUBLIC_WIKI_REMOTE:-git@github.com:degoya/rDownloader.wiki.git}" \
            "no clone at $wiki yet, the export makes it"
    elif [[ "$push_by" == person ]]; then
        only_reads "GitHub wiki" "$wiki" origin "$by_person"
    else
        takes "GitHub wiki" "$wiki" "$PROBE"
    fi

    site="${RD_WEBSITE_DIR:-$HOME/projects/rdownloader-website}"
    site_ref="refs/heads/${RD_WEBSITE_BRANCH:-main}"
    if [[ ! -e "$site/.git" ]]; then
        finding website "NO CHECKOUT at $site (RD_WEBSITE_DIR)"
    elif [[ "$push_by" == person ]]; then
        only_reads website "$site" origin "$by_person"
    else
        takes website "$site" "$site_ref:$site_ref"
    fi
fi

if [[ "$failed" -ne 0 ]]; then
    echo "a push target is not ready (above): nothing was pushed, and nothing is built until it is" >&2
    exit 1
fi
echo "every push target answers"
