# shellcheck shell=bash
# shellcheck disable=SC2154  # the globals are release-pipeline.sh's, which sources this file
#
# The refs a release publishes, in one list (RD-1620-21). Protected refs are pushed by a person, not
# by the chain's account, and until 1.62 the chain stopped for that twice: at `push` and again in
# `publish-public`. Now `prepare-public` makes every commit first and writes this list, and `push`
# stops once, with every command. A --resume asks each remote, read only (`git ls-remote`), and goes
# on only when every ref is at the id prepared here.
#
# The list: $LOG's neighbour release-refs-<version>.tsv, `nonce<TAB><nonce>` on the first line,
# then per ref, in the order they have to be pushed,
#
#   <repository>  <checkout>  <ref>  <object id>  <commit id>  <why here>
#
# The object id is what ls-remote answers: a tag's own for an annotated tag.
#
# Who pushes: RD_RELEASE_PUSH_BY, from the environment or private/machine.sh (lib/machine.sh) —
# `chain` (default) pushes here, and falls back to the list when a remote refuses; `person` never
# tries.

# A step's exit when nothing failed and the chain waits for somebody (run_step).
RD_HALT=75

rd_refs_file() { printf '%s/artifacts/release-refs-%s.tsv\n' "$ROOT" "$VERSION"; }

# Appends ref $3 of checkout $2, named $1, with reason $4, at the id it has there now.
rd_refs_add() {
    local id commit
    if ! id="$(git -C "$2" rev-parse --verify --quiet "$3")" \
        || ! commit="$(git -C "$2" rev-parse --verify --quiet "$3^{commit}")"; then
        echo "$1 has no $3 to publish ($2)" >&2
        return 1
    fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$id" "$commit" "$4" >> "$(rd_refs_file)"
}

# Writes the list. The order is the order of the pushes; each reason says what depends on it.
rd_refs_prepare() {
    local wiki="${RD_PUBLIC_WIKI_DIR:-$HOME/projects/rDownloader-public.wiki}"
    local site="${RD_WEBSITE_DIR:-$HOME/projects/rdownloader-website}"
    printf 'nonce\t%s\n' "$NONCE" > "$(rd_refs_file)" || return 1
    if [[ "$PRERELEASE" -eq 0 ]]; then
        rd_refs_add GitLab "$ROOT" "refs/heads/$MAIN_BRANCH" \
            "the private side first: nothing is public that it does not have" || return 1
    fi
    rd_refs_add GitLab "$ROOT" "refs/heads/$RELEASE_BRANCH" "with it" || return 1
    rd_refs_add GitLab "$ROOT" "refs/tags/v$VERSION" "after the branch that holds its commit" || return 1
    rd_refs_add "GitHub repository" "$PUBLIC_DIR" refs/heads/main \
        "before its tag: the workflows that follow the tag's Release run (channels.yml, repro.yml) are read from main" \
        || return 1
    rd_refs_add "GitHub repository" "$PUBLIC_DIR" "refs/tags/v$VERSION" \
        "after main: it starts release.yml, which publishes the release and the plugins" || return 1
    [[ "$PRERELEASE" -eq 0 ]] || return 0
    rd_refs_add "GitHub wiki" "$wiki" "refs/heads/${RD_PUBLIC_WIKI_BRANCH:-master}" \
        "after the release it describes, before the website that links its pages" || return 1
    rd_refs_add website "$site" "refs/heads/${RD_WEBSITE_BRANCH:-main}" \
        "last: it names the release's files and the wiki's pages (sources only, no deploy)"
}

# Loads the list into RD_REFS, one line per ref; refuses one that is not this run's.
rd_refs_load() {
    local file; file="$(rd_refs_file)"
    if [[ "$(head -n 1 "$file" 2> /dev/null)" != "nonce"$'\t'"$NONCE" ]]; then
        echo "$file is not this run's list of prepared refs; prepare-public writes it" >&2
        return 1
    fi
    mapfile -t RD_REFS < <(tail -n +2 "$file")
    [[ ${#RD_REFS[@]} -gt 0 ]] || { echo "$file names no ref" >&2; return 1; }
}

# The id ref $2 has on the origin of checkout $1, empty when it is not there; fails when the remote
# does not answer. Read only, and never a question on a terminal nobody watches.
rd_refs_remote_id() {
    local answer
    answer="$(GIT_TERMINAL_PROMPT=0 git -C "$1" ls-remote origin "$2" < /dev/null)" || return 1
    awk -v ref="$2" '$2 == ref { print $1; exit }' <<< "$answer"
}

# Compares every ref with its remote, says how each stands, and leaves the lines that do not match,
# in order, in RD_REFS_LEFT.
rd_refs_compare() {
    local line name dir ref id commit _ remote state
    RD_REFS_LEFT=()
    for line in "${RD_REFS[@]}"; do
        IFS=$'\t' read -r name dir ref id commit _ <<< "$line"
        if ! remote="$(rd_refs_remote_id "$dir" "$ref")"; then
            state="NOT ANSWERED: the remote could not be read"
        elif [[ -z "$remote" ]]; then
            state="MISSING: the remote does not have it"
        elif [[ "$remote" != "$id" ]]; then
            state="DIFFERENT: the remote has ${remote:0:12}, prepared is ${id:0:12}"
        else
            state=""
        fi
        printf '  %-18s %-28s %s  %s\n' "$name" "$ref" "${commit:0:12}" "${state:-ok}"
        [[ -z "$state" ]] || RD_REFS_LEFT+=("$line")
    done
}

# The push commands for the lines $@, numbered, each with its repository, ref, commit and reason.
# The prepared id is pushed, not whatever the branch holds by then.
rd_refs_commands() {
    local line name dir ref id commit why url count=0
    for line in "$@"; do
        IFS=$'\t' read -r name dir ref id commit why <<< "$line"
        count=$((count + 1))
        # Without the user name or token an https address may carry.
        url="$(git -C "$dir" remote get-url origin 2> /dev/null | sed -E 's#^([a-z+]+://)[^@/]*@#\1#')"
        printf '%2d. %s, %s at commit %s\n' "$count" "$name" "$ref" "$commit"
        printf '    to:  %s\n    why here: %s\n' "${url:-no origin}" "$why"
        printf '    git -C %q push origin %s:%s\n' "$dir" "$id" "$ref"
    done
}

# Who pushes: `chain` or `person`.
rd_refs_push_by() {
    local by; by="$(rd_machine_value RD_RELEASE_PUSH_BY)"
    case "${by:-chain}" in
        chain|person) echo "${by:-chain}" ;;
        *) echo "RD_RELEASE_PUSH_BY is chain or person, not '$by'" >&2; return 1 ;;
    esac
}

# The first step of a chain that pushes (RD-1650-02): every target is there and would take the push.
step_push_targets() {
    RELEASE_BRANCH="$RELEASE_BRANCH" MAIN_BRANCH="$MAIN_BRANCH" scripts/release-push-targets.sh "$VERSION"
}

# The one step that publishes. As `chain` it pushes each ref the remote does not have yet, in
# order, and stops pushing at the first refusal, because the later ones rely on it. Then every ref
# is compared, whoever pushed it: all at the prepared ids is a pass, anything else halts with the
# commands still to run.
step_push() {
    local by line name dir ref id _
    by="$(rd_refs_push_by)" || return 1
    rd_refs_load || return 1
    echo "the refs of $VERSION, prepared and on the remotes:"
    rd_refs_compare
    if [[ ${#RD_REFS_LEFT[@]} -gt 0 && "$by" == chain ]]; then
        for line in "${RD_REFS_LEFT[@]}"; do
            IFS=$'\t' read -r name dir ref id _ <<< "$line"
            echo "==> pushing $name $ref"
            if ! GIT_TERMINAL_PROMPT=0 git -C "$dir" push origin "$id:$ref" < /dev/null; then
                echo "!! $name refused $ref; nothing after it is pushed" >&2
                break
            fi
        done
        echo "the remotes after the pushes:"
        rd_refs_compare
    fi
    if [[ ${#RD_REFS_LEFT[@]} -eq 0 ]]; then
        echo "all ${#RD_REFS[@]} refs are at the prepared ids"
        return 0
    fi
    echo
    echo "${#RD_REFS_LEFT[@]} of ${#RD_REFS[@]} refs are not at the prepared ids. Everything is prepared; push them, in this order:"
    echo
    rd_refs_commands "${RD_REFS_LEFT[@]}"
    echo
    echo "A DIFFERENT ref is never forced: find out who moved it first."
    return "$RD_HALT"
}
