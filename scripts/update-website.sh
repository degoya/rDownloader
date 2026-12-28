#!/usr/bin/env bash
#
# Brings the marketing site (rdownloader.net) to a release (RD-130-23).
#
# The site is its own repository (~/projects/rdownloader-website, Nuxt, statically generated).
# Every release fact it shows — version, release date, the tag, the download assets, the
# container image, the handbook links — derives from one file, app/data/release.json, and this
# script sets it: the version, today's date (kept as it is when the file already names this
# version with a date, so a re-run does not move the release date; an empty date is the
# placeholder of a version prepared before its tag and is filled), the number of bundled plugins
# (counted as doc-facts.py counts them) and the repository, which stays. Then it
# checks that every public wiki page the site links to exists in the exported wiki, runs the
# site's tests, generates it, checks that the download page of every language links this version's
# assets, and commits "Release <version>" in the site repository.
#
# The site's text is not touched. New features go into the wiki; the site changes, by hand, only
# where one of its statements is no longer true, and its tests hold every page to a word budget.
#
# A pre-release (`X.Y.Z-beta.N`) is refused: the site offers the stable release, and a beta
# reaches it only as the stable release it leads to (owner, 2026-09-30).
#
# Nothing leaves this machine without --push, and even then only the commit. The script never
# deploys: scripts/deploy.py in the site repository publishes .output/public/ on the owner's word,
# and the last line names that directory.
#
# Usage:
#   scripts/update-website.sh 1.3.0           # set, test, generate, commit
#   scripts/update-website.sh 1.3.0 --push    # ... and push the site's branch
#
# Environment:
#   RD_WEBSITE_DIR          the site's checkout (default: ~/projects/rdownloader-website)
#   RD_WEBSITE_BRANCH       the branch a release is committed on (default: main)
#   RD_PUBLIC_WIKI_DIR      the public wiki's clone, as for export-wiki.sh
#                           (default: ~/projects/rDownloader-public.wiki)
#
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=lib/release-tag.sh
source "$ROOT/scripts/lib/release-tag.sh"

SITE="${RD_WEBSITE_DIR:-$HOME/projects/rdownloader-website}"
SITE_BRANCH="${RD_WEBSITE_BRANCH:-main}"
WIKI_DIR="${RD_PUBLIC_WIKI_DIR:-$HOME/projects/rDownloader-public.wiki}"
DATA="app/data/release.json"

VERSION=""
DO_PUSH=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --push) DO_PUSH=1; shift ;;
        -h|--help) sed -n '2,34p' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *)
            [[ -z "$VERSION" ]] || { echo "unexpected argument: $1" >&2; exit 2; }
            VERSION="$1"; shift ;;
    esac
done
if ! rd_release_version "$VERSION"; then
    echo "usage: scripts/update-website.sh <version> [--push]" >&2
    exit 2
fi
if rd_is_prerelease "$VERSION"; then
    echo "$VERSION is a pre-release: the website stays on the last stable release until the next one" >&2
    exit 2
fi

[[ -f "$SITE/$DATA" ]] || { echo "$SITE/$DATA not found: is RD_WEBSITE_DIR the site's checkout?" >&2; exit 1; }
branch="$(git -C "$SITE" symbolic-ref --quiet --short HEAD || true)"
[[ "$branch" == "$SITE_BRANCH" ]] \
    || { echo "the site is on '${branch:-a detached HEAD}', a release goes on '$SITE_BRANCH' (RD_WEBSITE_BRANCH)" >&2; exit 1; }
[[ -z "$(git -C "$SITE" status --porcelain)" ]] \
    || { echo "the site's checkout has uncommitted changes; commit or remove them first" >&2; exit 1; }
[[ -d "$WIKI_DIR" ]] || { echo "the public wiki clone $WIKI_DIR is missing; run export-wiki.sh first" >&2; exit 1; }

echo "==> checking the site's handbook links against $WIKI_DIR"
missing=0
while read -r page; do
    if [[ -z "$(find "$WIKI_DIR" -path "$WIKI_DIR/.git" -prune -o -name "$page.md" -print -quit)" ]]; then
        echo "!! the site links the wiki page '$page', which the public wiki does not have" >&2
        missing=1
    fi
done < <(grep -o "wiki('[^']*')" "$SITE/app/utils/release.ts" | sed "s/^wiki('//; s/')$//")
[[ "$missing" -eq 0 ]] || exit 1

# From here on a failure puts the data file back, so that the next run finds a clean checkout.
restore() { git -C "$SITE" checkout --quiet -- "$DATA"; }
# shellcheck disable=SC2154  # `status` is assigned inside the trap string itself
trap 'status=$?; [[ $status -eq 0 ]] || restore; exit $status' EXIT

echo "==> setting $DATA to $VERSION"
python3 - "$SITE/$DATA" "$VERSION" "$(date +%F)" "$ROOT/plugins" <<'PY'
import json
import os
import sys

path, version, today, plugins = sys.argv[1:]
with open(path, encoding="utf-8") as handle:
    data = json.load(handle)
if data.get("version") != version or not data.get("date"):
    data["date"] = today
data["version"] = version
# The bundled plugins, counted as scripts/lib/doc-facts.py counts them: the examples are built
# but not bundled.
data["plugins"] = sum(
    os.path.isfile(os.path.join(plugins, entry, "manifest.toml")) and not entry.startswith("example-")
    for entry in os.listdir(plugins)
)
with open(path, "w", encoding="utf-8") as handle:
    json.dump(data, handle, indent=2)
    handle.write("\n")
print(f"   version {data['version']}, date {data['date']}, {data['plugins']} plugins, repository {data['repo']}")
PY

cd "$SITE"
[[ -d node_modules ]] || { echo "==> pnpm install"; pnpm install --frozen-lockfile; }
echo "==> the site's tests"
pnpm test
echo "==> generating the site"
pnpm run generate
for locale in i18n/locales/*/; do
    locale="$(basename "$locale")"
    page=".output/public/$locale/download/index.html"
    [[ "$locale" != en ]] || page=".output/public/download/index.html"
    grep -qs "releases/download/v$VERSION/" "$page" \
        || { echo "!! the generated download page $page does not link the v$VERSION assets" >&2; exit 1; }
done

if git diff --quiet -- "$DATA"; then
    echo "==> the site already names $VERSION; nothing to commit"
else
    git add -- "$DATA"
    git commit --quiet -m "Release $VERSION"
    echo "==> committed 'Release $VERSION' on $SITE_BRANCH ($(git rev-parse --short HEAD))"
fi
trap - EXIT

if [[ "$DO_PUSH" -eq 1 ]]; then
    echo "==> pushing $SITE_BRANCH"
    git push origin "$SITE_BRANCH"
else
    echo "==> not pushed; publish with: git -C $SITE push origin $SITE_BRANCH"
fi

echo "==> website built in $SITE/.output/public — deploy on the owner's word: (cd $SITE && python3 scripts/deploy.py --apply)"
