# shellcheck shell=bash
#
# The record of the public CI's greens, per runner image and tree, split from verified.sh
# (RD-1280-08), which sources it: callers source verified.sh and find these functions there.
# Expects verified.sh's rd_non_doc_paths, rd_is_version_file, rd_version_lines_only and
# rd_workspace_version.

# --- GitHub greens, per platform (RD-160-06) ---------------------------------------------------
#
# The public CI costs an hour per platform; its runners cost nothing, the repository being public
# (RD-1120-07), but the hour is the wave's critical path. A wave's integration branch goes
# through it on Linux and Windows; the release candidate made from it differs only in the version
# lines of the bump and the release's documentation, and ran all three platforms again anyway —
# 1.5.0 was released by hand without --push for that reason, with macOS dispatched alone. The
# record says which runner image was green for which tree, and a run only dispatches the images
# no record covers. A red run records nothing, so red still holds the merge.
#
# One file for the whole repository, in the common git directory: every worktree sees it, it is
# never tracked, and deleting target/ does not throw away greens that cost an hour each.

# The record file of the repository checkout $1 belongs to.
rd_ci_record_file() {
    printf '%s/rd-verified-ci\n' "$(git -C "$1" rev-parse --path-format=absolute --git-common-dir)"
}

# The files a release changes besides its version lines (RD-1560-28): scripts/migration-baselines.sh
# moves the migration-forward suite's ratchet to the release before the chain starts, one line in
# each. Their tests run on Linux on this machine, in the release chain's test step (both files are
# in scripts/lib/version-tests.list), and not again on GitHub (owner, 2026-12-09). Until 1.55.0 the two
# lines made every image and release workflow "to run" for the candidate, 68 of the chain's 73
# minutes.
RD_CI_RELEASE_OWN_FILES=(crates/rd-db/tests/database/migration_forward.rs
    crates/rd-db/tests/database/migration_forward/baselines.rs)

# Whether trees $2 and $3 of checkout $1 hold the same content up to documentation and a version
# bump: every differing path is documentation (rd_non_doc_paths), a version file or one of
# RD_CI_RELEASE_OWN_FILES, and in the version files every changed line carried the workspace
# version of $2 and carries the one of $3. The version files as a whole are compared, so a
# dependency moved in Cargo.lock does not pass. The release's own files pass only beside a version
# bump and only with nothing changed in them but the baseline rows (rd_baseline_lines_only).
rd_tree_same_but_versions() {
    local root="$1" from="$2" to="$3" changes path version_files=0 release_files=0 old new
    changes="$(git -C "$root" diff --no-renames --name-only "$from" "$to" 2> /dev/null)" || return 1
    while read -r path; do
        [[ -n "$path" ]] || continue
        if rd_is_release_own_file "$path"; then
            release_files=1
            continue
        fi
        rd_is_version_file "$path" || return 1
        version_files=1
    done < <(rd_non_doc_paths <<< "$changes")
    [[ "$version_files" -eq 1 || "$release_files" -eq 1 ]] || return 0
    old="$(git -C "$root" show "$from:Cargo.toml" 2> /dev/null | rd_workspace_version)"
    new="$(git -C "$root" show "$to:Cargo.toml" 2> /dev/null | rd_workspace_version)"
    [[ -n "$old" && -n "$new" && "$old" != "$new" ]] || return 1
    git -C "$root" diff -U0 "$from" "$to" -- "${RD_VERSION_FILES[@]}" | rd_version_lines_only "$old" "$new" || return 1
    [[ "$release_files" -eq 1 ]] || return 0
    git -C "$root" diff --no-renames -U0 "$from" "$to" -- "${RD_CI_RELEASE_OWN_FILES[@]}" | rd_baseline_lines_only
}

# Whether path $1 is one of RD_CI_RELEASE_OWN_FILES.
rd_is_release_own_file() {
    local file
    for file in "${RD_CI_RELEASE_OWN_FILES[@]}"; do
        [[ "$1" == "$file" ]] && return 0
    done
    return 1
}

# Whether the diff on stdin (git diff -U0) changes no line but the ones scripts/migration-baselines.sh
# writes: the BASELINES table and the `every_release_baseline!` rows. Anything else in those files
# is code, which the green did not see.
rd_baseline_lines_only() {
    local lines
    lines="$(grep -E '^[-+]' | grep -vE '^(\+\+\+|---) ' || true)"
    [[ -n "$lines" ]] || return 1
    ! grep -qvE '^[-+](const BASELINES: &\[\(&str, i64\)\] = &\[.*\];|    the_[0-9_]+_baseline_upgrades_with_its_queue_intact => "[0-9.]+",)$' <<< "$lines"
}

# Records that the public CI was green on runner image(s) $3... for tree $2 of checkout $1 — or
# for a release workflow, under its file name (`e2e.yml`, RD-1120-07).
rd_record_ci() {
    local root="$1" tree="$2" file image
    shift 2
    file="$(rd_ci_record_file "$root")"
    for image in "$@"; do
        printf '%s %s %s\n' "$image" "$tree" "$(date -Is)" >> "$file"
    done
}

# The items whose green covers only the very tree it ran on (RD-1520-07): release-candidate.yml
# builds the release binaries, whose version line is what they report, so a green before the bump
# is no green of the candidate.
RD_CI_EXACT_ITEMS=(release-candidate.yml)

# The tree whose recorded green on runner image $3 covers tree $2 of checkout $1: that tree, or
# one it differs from only in documentation and version lines (never for RD_CI_EXACT_ITEMS).
# Nothing when none does.
rd_ci_covering() {
    local root="$1" tree="$2" image="$3" recorded candidate
    recorded="$(awk -v image="$image" '$1 == image { print $2 }' "$(rd_ci_record_file "$root")" 2> /dev/null | sort -u || true)"
    if grep -qxF "$tree" <<< "$recorded"; then
        printf '%s\n' "$tree"
        return 0
    fi
    [[ " ${RD_CI_EXACT_ITEMS[*]} " != *" $image "* ]] || return 0
    while read -r candidate; do
        [[ -n "$candidate" ]] || continue
        if rd_tree_same_but_versions "$root" "$candidate" "$tree"; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done <<< "$recorded"
}
