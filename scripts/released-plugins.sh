#!/usr/bin/env bash
#
# Fetches the signed plugin packages of a release, the ones `build-plugins.sh --list-unbumped` and
# `plugin-bump.sh --cascade` compare the plugins here with (RD-1740-01). Without them both used to
# answer "nothing to raise": in 1.73 that hid 40 plugins changed under the versions 1.72 shipped.
#
#   scripts/released-plugins.sh           # the newest release tagged here
#   scripts/released-plugins.sh 1.73.0    # that one
#
# From the public release page, without an account, into dist/released-plugins/ of the main checkout.
# Every file is held against the release's SHA256SUMS and then against the publisher key this tree
# trusts (`rd-pack plugin verify`); the folder is replaced only when all of them pass, and its file
# RELEASE names the version. Builds rd-pack, so it takes the lock of the other build scripts.
#
# Environment:
#   RD_PUBLIC_REPO  the GitHub repository (degoya/rDownloader)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=lib/lanes.sh
source "$ROOT/scripts/lib/lanes.sh"
# shellcheck source=lib/release-tag.sh
source "$ROOT/scripts/lib/release-tag.sh"
# shellcheck source=lib/jobs.sh
source "$ROOT/scripts/lib/jobs.sh"
# shellcheck source=lib/lock.sh
source "$ROOT/scripts/lib/lock.sh"
cd "$ROOT"

case "${1:-}" in
    -h | --help) sed -n '2,18p' "$0"; exit 0 ;;
esac
version="${1:-}"
if [[ -z "$version" ]]; then
    version="$(rd_release_tag_at_most "")"
    version="${version#v}"
fi
if ! rd_release_version "$version" || [[ $# -gt 1 ]]; then
    echo "usage: scripts/released-plugins.sh [X.Y.Z]; without a release tag here the version is needed" >&2
    exit 2
fi

rd_take_lock "$@"

destination="$(rd_main_root "$ROOT")/dist/released-plugins"
mkdir -p "$(dirname "$destination")"
work="$(mktemp -d "$(dirname "$destination")/.released-plugins.XXXXXX")"
trap 'rm -rf "$work"' EXIT
page="https://github.com/${RD_PUBLIC_REPO:-degoya/rDownloader}/releases/download/plugins-v$version"
fetch=(curl --fail --silent --show-error --location --retry 3 --connect-timeout 20 --max-time 300)

echo "==> the signed plugins of $version"
"${fetch[@]}" --output "$work/SHA256SUMS" "$page/SHA256SUMS" \
    || { echo "the release plugins-v$version could not be read at $page" >&2; exit 1; }
# Only plain package names: the list decides what is written where.
mapfile -t packages < <(sed -nE 's|^[0-9a-f]{64}  (\./)?([a-z0-9-]+-[0-9]+\.[0-9]+\.[0-9]+\.rdplug)$|\2|p' "$work/SHA256SUMS")
[[ ${#packages[@]} -gt 0 ]] || { echo "the SHA256SUMS of plugins-v$version names no package" >&2; exit 1; }
mkdir "$work/packages"
downloads=()
for package in "${packages[@]}"; do
    downloads+=(--output "$work/packages/$package" "$page/$package")
done
"${fetch[@]}" --parallel --parallel-max 8 "${downloads[@]}"
(cd "$work/packages" && grep -E '\.rdplug$' ../SHA256SUMS | sha256sum --check --quiet --strict) \
    || { echo "a package is not the one its release lists; nothing was replaced" >&2; exit 1; }

CARGO_TARGET_DIR="$(rd_target_dir "$ROOT")"
export CARGO_TARGET_DIR
CARGO_BUILD_JOBS="$JOBS" cargo build --quiet --locked --profile release-test -j "$JOBS" -p rd-pack
for package in "${packages[@]}"; do
    "$CARGO_TARGET_DIR/release-test/rd-pack" plugin verify "$work/packages/$package" > "$work/verify.log" 2>&1 || {
        cat "$work/verify.log" >&2
        echo "$package carries no signature this tree trusts; nothing was replaced" >&2
        exit 1
    }
done
echo "$version" > "$work/packages/RELEASE"
rm -rf "$destination"
mv "$work/packages" "$destination"
echo "==> ${#packages[@]} packages of $version, signatures verified: $destination"
