# shellcheck shell=bash
# Shared by export-public.sh and export-wiki.sh (RD-130-23): the secret scanner, the exclude list
# and the link check against it, the identity that authors a public commit, and the local clone
# whose tree an export replaces.
#
# Sourced, never run. Every function exits the calling script on a refusal, with the reason.

# Sets GITLEAKS_BIN: $GITLEAKS, else `gitleaks` on PATH, and nothing else. A fallback to a fixed
# path under /tmp let whatever binary sat there — stale, or planted by another user of the
# machine — decide whether secrets reach the public export (audit K7). A GITLEAKS that names no
# executable is refused rather than replaced by the one on PATH.
rd_public_find_gitleaks() {
    GITLEAKS_BIN="${GITLEAKS:-}"
    if [[ -n "$GITLEAKS_BIN" && ! -x "$GITLEAKS_BIN" ]]; then
        echo "GITLEAKS=$GITLEAKS_BIN is not an executable file." >&2
        echo "Nothing is exported without the secret scan." >&2
        exit 1
    fi
    if [[ -z "$GITLEAKS_BIN" ]]; then
        GITLEAKS_BIN="$(command -v gitleaks || true)"
    fi
    if [[ -z "$GITLEAKS_BIN" ]]; then
        echo "gitleaks not found: put it on PATH or name it with GITLEAKS=<path>." >&2
        echo "Nothing is exported without the secret scan. Releases: https://github.com/gitleaks/gitleaks/releases" >&2
        exit 1
    fi
}

# Sets AUTHOR_NAME and AUTHOR_EMAIL from the identity set in the public clone $1 itself. The
# machine's or this repository's own is never taken: public commits and tags carry the owner's name.
rd_public_find_author() {
    AUTHOR_NAME="$(git -C "$1" config --local user.name || true)"
    AUTHOR_EMAIL="$(git -C "$1" config --local user.email || true)"
    if [[ -z "$AUTHOR_NAME" || -z "$AUTHOR_EMAIL" ]]; then
        echo "nothing is committed: set the public identity in the clone itself, once:" >&2
        echo "    git -C $1 config --local user.name <name>; the same for user.email" >&2
        exit 1
    fi
}

# Scans directory $1 from inside it, so that a .gitleaks.toml at its root applies.
rd_public_scan() {
    echo "==> gitleaks on the export"
    if ! (cd "$1" && "$GITLEAKS_BIN" dir . --no-banner --redact --exit-code 1); then
        echo "!! gitleaks found something in the export; nothing was committed." >&2
        echo "   A real secret is removed at the source. A fixture gets an entry in .gitleaks.toml." >&2
        exit 1
    fi
}

# Removes from tree $1 every path the exclude list $2 names (its header states the format); a
# path the tree does not have is named, not an error. Shared by the export and the preflight's
# secret scan (scripts/lib/preflight.sh), so both scan the same public tree.
rd_public_exclude() {
    local stage="$1" list="$2" line path excluded=0
    while IFS= read -r line || [[ -n "$line" ]]; do
        path="${line%%#*}"
        path="${path#"${path%%[![:space:]]*}"}"
        path="${path%"${path##*[![:space:]]}"}"
        [[ -n "$path" ]] || continue
        case "$path" in
            /*|*..*) echo "refusing exclude entry outside the tree: $path" >&2; exit 1 ;;
        esac
        path="${path%/}"
        if [[ -e "$stage/$path" || -L "$stage/$path" ]]; then
            rm -rf -- "${stage:?}/$path"
            excluded=$((excluded + 1))
        else
            echo "    (not in this tree: $path)"
        fi
    done < "$list"
    echo "    left out $excluded path(s) named in scripts/public-exclude.txt"
}

# Refuses a link in tree $1 into a path the exclude list $2 names: it would be dead in the
# public repository. $3 is `--wiki` for a converted wiki tree, whose relative links name wiki
# pages rather than repository paths. The rules are in lib/public-links.py.
rd_public_check_links() {
    local findings
    echo "==> links into paths the public repository leaves out"
    if ! findings="$(python3 "$ROOT/scripts/lib/public-links.py" "$@")"; then
        echo "!! the export links into what it leaves out; nothing was committed:" >&2
        printf '%s\n' "$findings" | sed 's/^/   /' >&2
        echo "   Point the link at the public wiki (https://github.com/degoya/rDownloader/wiki) or drop it." >&2
        exit 1
    fi
    echo "    none"
}

# What names the internal planning: the job files under the roadmap and the working card for coding
# agents, neither of which the public repository has; and what belongs to the machines and projects
# around this one: their paths, where keys and access files lie, their names (RD-1620-23). Written so that the pattern does not name
# them itself.
RD_PUBLIC_PLANNING_PATTERN='roadmap[/]jobs|AGENTS[.]md|/home/(degoya|claude)/|/srv/(ai|samba)/|[Oo]rchestrator|r[M]ail|[.]config/rdownloader/'

# Refuses tree $1 while a line in it names the internal planning (RD_PUBLIC_PLANNING_PATTERN): a
# reader of the public repository would be sent to a file that is not there, and a warning that
# nobody had to act on let it grow to 187 lines (RD-1600-07). The exclude list is the one file
# that has to name what it leaves out, and is not read.
rd_public_check_planning() {
    local findings
    echo "==> references to the internal planning"
    findings="$(cd "$1" && grep -rnE "$RD_PUBLIC_PLANNING_PATTERN" . \
        | grep -v '^\./scripts/public-exclude\.txt:' || true)"
    if [[ -n "$findings" ]]; then
        echo "!! $(wc -l <<< "$findings") line(s) in the export name the internal planning; nothing was committed:" >&2
        sed 's/^/   /' <<< "$findings" >&2
        echo "   Name a job by its id (RD-NNN-NN) and a rule by what it says, not by the file that keeps it." >&2
        exit 1
    fi
    echo "    none"
}

# Brings the clone $1 of $2 to the tip of branch $3, cloning it when missing. An empty remote
# — the very first export — leaves HEAD unborn on $3. `pub` runs git in it from then on.
rd_public_prepare_clone() {
    local dir="$1" remote="$2" branch="$3"
    RD_PUBLIC_CLONE="$dir"
    if [[ ! -d "$dir/.git" ]]; then
        [[ ! -e "$dir" ]] || { echo "$dir exists but is not a git clone" >&2; exit 1; }
        echo "==> cloning $remote into $dir"
        git clone "$remote" "$dir"
    fi
    if [[ -n "$(git -C "$dir" status --porcelain)" ]]; then
        echo "$dir has uncommitted changes; clean it up first — the export replaces its tree" >&2
        exit 1
    fi
    git -C "$dir" fetch --quiet --tags origin || { echo "cannot fetch $remote" >&2; exit 1; }

    if git -C "$dir" rev-parse --verify --quiet "refs/heads/$branch" > /dev/null; then
        git -C "$dir" checkout --quiet "$branch"
        if git -C "$dir" rev-parse --verify --quiet "refs/remotes/origin/$branch" > /dev/null; then
            git -C "$dir" merge --quiet --ff-only "origin/$branch" \
                || { echo "local $branch has diverged from origin/$branch" >&2; exit 1; }
        fi
    elif git -C "$dir" rev-parse --verify --quiet "refs/remotes/origin/$branch" > /dev/null; then
        git -C "$dir" checkout --quiet -b "$branch" "origin/$branch"
    else
        echo "    the repository has no $branch yet; this is its first commit"
        git -C "$dir" symbolic-ref HEAD "refs/heads/$branch"
    fi
}

# git in the clone rd_public_prepare_clone prepared: `pub commit …`. One copy instead of each
# export's own (RD-1280-15).
pub() { git -C "${RD_PUBLIC_CLONE:?rd_public_prepare_clone first}" "$@"; }

# Replaces everything in clone $1 but .git with the tree in $2 and stages the result. What
# rsync --delete --exclude=/.git would do, without needing rsync: a file the export no longer
# has is deleted, not left behind.
rd_public_replace_tree() {
    echo "==> replacing the tree of $1"
    find "$1" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf -- {} +
    cp -a "$2"/. "$1"/
    git -C "$1" add --all
}
