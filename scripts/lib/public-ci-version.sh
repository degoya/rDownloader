# shellcheck shell=bash
#
# The coming version of a tree on its way to a release (RD-1740-04).
#
# The migration baselines are committed before the version bump (RD-1280-23), so until the bump
# `the_baselines_are_the_last_two_releases` is green only with RD_RELEASE_VERSION, which the local
# check and the release chain set. GitHub's run did not know it: 1.73.0's ended red after two hours
# with 9351 of 9352 tests green. public-ci.sh asks here before it exports anything and hands the
# version to ci.yml's `release_version` input; scripts/ci-rust-tests.sh checks it once more.
#
# check.sh asks the same of its working tree (rd_check_coming_version, RD-1790-01): a --full by hand
# between the baselines' commit and the bump was red on that one test unless somebody set the
# variable.
#
# Sourced by scripts/public-ci.sh and scripts/check.sh, never run. A red ci.yml run still keeps the greens beside it from
# being recorded: rd_public_ci_wait ends at the first red run and does not wait for the others.

# shellcheck source=release-tag.sh
source "$(dirname "${BASH_SOURCE[0]}")/release-tag.sh"

PUBLIC_CI_BASELINES=crates/rd-db/tests/database/migration_forward.rs

# The release the newest baseline of commit $2 (checkout $1) names, when it is ahead of version $3;
# nothing when it is not, and for a tree without baselines. An empty commit is the working tree. Returns 1, said, when the row names no
# release: the run would be red on it.
rd_public_ci_coming_version() {
    local root="$1" commit="$2" version="$3" source row newest
    if [[ -n "$commit" ]]; then
        source="$(git -C "$root" show "$commit:$PUBLIC_CI_BASELINES" 2> /dev/null)" || return 0
    else
        source="$(cat "$root/$PUBLIC_CI_BASELINES" 2> /dev/null)" || return 0
    fi
    row="$(sed -nE '/^const BASELINES:/,/\];/p' <<< "$source" | grep -oE '\("[^"]*"' | tail -n 1)" || true
    newest="${row#(\"}"
    newest="${newest%\"}"
    if ! rd_release_version "$newest" || rd_is_prerelease "$newest"; then
        echo "the newest migration baseline in $PUBLIC_CI_BASELINES names no release: '$newest'" >&2
        echo "write it with: scripts/migration-baselines.sh X.Y.Z" >&2
        return 1
    fi
    [[ "$newest" != "$version" ]] || return 0
    [[ "$(printf '%s\n%s\n' "$newest" "$version" | sort -V | tail -n 1)" == "$newest" ]] || return 0
    echo "$newest"
}

# Exports RD_RELEASE_VERSION for the Rust tests of checkout $1 when its baselines are ahead of its
# workspace version $2, and says so. A version the caller set stands. A row that names no release is
# left to the test, which fails on it.
rd_check_coming_version() {
    local coming
    [[ -z "${RD_RELEASE_VERSION:-}" ]] || return 0
    coming="$(rd_public_ci_coming_version "$1" "" "$2")" || return 0
    [[ -n "$coming" ]] || return 0
    export RD_RELEASE_VERSION="$coming"
    echo
    echo "==> the migration baselines are at $coming, the workspace at $2: the tests run for release $coming"
}
