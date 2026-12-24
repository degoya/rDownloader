#!/usr/bin/env bash
#
# scripts/release-push-targets.sh (RD-1650-02) against bare repositories beside a scratch tree:
# every target of a release answers and would take the push, and nothing reaches it; a target that
# is away, one that can be read but not written, a branch behind its remote and a tag the remote
# already has are each named, all of them in one run; a pre-release leaves out main, the wiki and
# the website; where a person pushes, only the public repository, which the chain pushes the
# candidate to, is asked for the right to write; no user or token of an address is printed. That
# the chain stops on it is release-chain.sh's and release-start-preconditions.sh's.
#
#   scripts/tests/release-push-targets.sh
# shellcheck disable=SC2016  # expect_true evaluates its condition later
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
# No remote but the ones made here, whatever a default says.
export GIT_ALLOW_PROTOCOL=file
unset RELEASE_BRANCH MAIN_BRANCH RD_RELEASE_PUSH_BY RD_PUBLIC_WIKI_BRANCH RD_WEBSITE_BRANCH

# new_case <name>: a tree and three clones, each with its bare remote, all up to date.
new_case() {
    CASE="$SCRATCH/$1"
    TREE="$CASE/tree"
    export RD_PUBLIC_DIR="$CASE/public" RD_PUBLIC_WIKI_DIR="$CASE/wiki" RD_WEBSITE_DIR="$CASE/site"
    export RD_PUBLIC_REMOTE="$CASE/public.git" RD_PUBLIC_WIKI_REMOTE="$CASE/wiki.git"
    local name branch
    for name in tree public wiki site; do
        branch=main
        [[ "$name" != wiki ]] || branch=master
        git init -q --bare -b "$branch" "$CASE/$name.git"
        git init -q -b "$branch" "$CASE/$name"
        git -C "$CASE/$name" remote add origin "$CASE/$name.git"
        git -C "$CASE/$name" commit -q --allow-empty -m base
        git -C "$CASE/$name" push -q origin "$branch"
    done
    git -C "$TREE" checkout -q -b development
    git -C "$TREE" push -q origin development
    git -C "$TREE" commit -q --allow-empty -m "the release"
    mkdir -p "$TREE/scripts/lib"
    cp "$ROOT/scripts/release-push-targets.sh" "$TREE/scripts/"
    cp "$ROOT/scripts/lib/"{machine,release-tag,release-refs}.sh "$TREE/scripts/lib/"
}
targets() { run_status "$TREE/scripts/release-push-targets.sh" "${1:-9.9.9}"; }
# Every ref of every remote.
remote_refs() { for name in tree public wiki site; do git -C "$CASE/$name.git" for-each-ref; done; }

new_case ready
before="$(remote_refs)"
printf '#!/bin/sh\ntouch "%s/hook-ran"\n' "$CASE" > "$TREE/.git/hooks/pre-push"
chmod +x "$TREE/.git/hooks/pre-push"
targets
expect_status "every target ready" 0
expect "each of the four said so" 4 "$(grep -c '  ok, would take the push$' <<< "$output")"
expect "no remote has another ref than before" "$before" "$(remote_refs)"
expect_true "no local pre-push hook ran" '[[ ! -e "$CASE/hook-ran" ]]'

# Two findings at once: the wiki is away, the website can be read but not written.
mv "$CASE/wiki.git" "$CASE/away.git"
git -C "$CASE/site" config remote.origin.pushurl "$CASE/no-such.git"
targets
expect_status "a target away, another without the right to write: refused" 1
expect_true "the first named as not reachable" 'grep -qE "^  GitHub wiki +NOT REACHABLE$" <<< "$output"'
expect_true "the second as not taking the push" 'grep -qE "^  website +WOULD NOT TAKE THE PUSH$" <<< "$output"'
expect "the other two asked all the same" 2 "$(grep -c '  ok, would take the push$' <<< "$output")"
expect_output "nothing was done" "nothing was pushed, and nothing is built until it is"
targets 9.9.9-beta.1
expect_status "a pre-release asks neither the wiki nor the website" 0
RD_RELEASE_PUSH_BY=person targets
expect_status "a person pushes: the wiki has to answer all the same" 1
mv "$CASE/away.git" "$CASE/wiki.git"
RD_RELEASE_PUSH_BY=person targets
expect_status "and nothing asks for the right to write where the chain does not push" 0
expect "but in the public repository, for the candidate" "GitHub repository" \
    "$(sed -n 's/^  \(.*[^ ]\) *ok, would take the push$/\1/p' <<< "$output")"
git -C "$CASE/public" config remote.origin.pushurl "$CASE/no-such.git"
RD_RELEASE_PUSH_BY=person targets
expect_status "whose refusal stops the chain then too" 1

new_case moved
other="$(git -C "$TREE" commit-tree 'HEAD^{tree}' -m "somebody else's")"
git -C "$TREE" push -q --force origin "$other:refs/heads/development"
targets
expect_status "a branch the remote has moved on: refused" 1
expect_true "naming GitLab and the branch" \
    'grep -qE "^  GitLab +WOULD NOT TAKE THE PUSH$" <<< "$output" && grep -qE "rejected.*development" <<< "$output"'
git -C "$TREE" push -q --force origin development
git -C "$TREE" push -q origin "$other:refs/tags/v9.9.9"
targets
expect_status "a tag the remote already has: refused" 1
expect_true "naming it" 'grep -qE "rejected.*v9\.9\.9" <<< "$output"'
git -C "$TREE" fetch -q origin tag v9.9.9
targets
expect_status "the same tag here and there: nothing to refuse, a --resume after the pushes" 0

new_case fresh
rm -rf "$CASE/public" "$CASE/wiki"
targets
expect_status "clones the export has yet to make: their remotes are read" 0
expect "both" 2 "$(grep -c 'ok, answers; no clone at ' <<< "$output")"
rm -rf "$CASE/site"
targets
expect_status "no checkout of the website: refused" 1
expect_output "naming where it was looked for" "NO CHECKOUT at $CASE/site (RD_WEBSITE_DIR)"

# A git that complains with the whole address, user and token included.
new_case secret
mkdir -p "$CASE/bin"
cat > "$CASE/bin/git" <<EOF_GIT
#!/usr/bin/env bash
[[ " \$* " != *" ls-remote "* ]] || { echo "fatal: no access to 'https://robot:tok-4711@example.invalid/x.git'" >&2; exit 128; }
exec "$(command -v git)" "\$@"
EOF_GIT
chmod +x "$CASE/bin/git"
PATH="$CASE/bin:$PATH" targets
expect_status "a remote that refuses the read: refused" 1
expect_output "git's own words are shown" "fatal: no access to 'https://example.invalid/x.git'"
expect_true "without the user and token of the address" '! grep -qE "robot|tok-4711" <<< "$output"'

run_status "$ROOT/scripts/release-push-targets.sh" 9.9
expect_status "no release version: usage" 2
RD_RELEASE_PUSH_BY=somebody targets
expect_status "nobody known pushes: usage" 2

finish_tests release-push-targets
