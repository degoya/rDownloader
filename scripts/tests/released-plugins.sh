#!/usr/bin/env bash
#
# scripts/released-plugins.sh and the question it is for (RD-1740-01), against a stub `curl` that
# serves a folder and a stub `rd-pack`: the packages of a release replace the folder only when every
# checksum and signature holds, and `build-plugins.sh --list-unbumped` fails without the packages of
# the newest release instead of naming nothing.
#
#   scripts/tests/released-plugins.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
export PAGE="$SCRATCH/page" RD_NO_LOCK=1 CARGO_TARGET_DIR="$SCRATCH/target" RD_PUBLIC_REPO=owner/repo
unset RD_PLUGIN_PACKAGES
mkdir -p "$PAGE" "$SCRATCH/bin" "$CARGO_TARGET_DIR/release-test"
# curl: every `--output <file> <address>` pair is a copy from $PAGE; the addresses are logged.
cat > "$SCRATCH/bin/curl" <<'EOF'
#!/usr/bin/env bash
while [[ $# -gt 0 ]]; do
    if [[ "$1" == --output ]]; then
        echo "$3" >> "$PAGE.asked"
        cp "$PAGE/${3##*/}" "$2" 2> /dev/null || exit 22
        shift 2
    fi
    shift
done
EOF
printf '#!/bin/sh\nexit 0\n' > "$SCRATCH/bin/cargo"
# rd-pack: a package that says "unsigned" does not verify.
printf '#!/bin/sh\n! grep -q unsigned "$3"\n' > "$CARGO_TARGET_DIR/release-test/rd-pack"
chmod +x "$SCRATCH/bin/"* "$CARGO_TARGET_DIR/release-test/rd-pack"
export PATH="$SCRATCH/bin:$PATH"

TREE="$SCRATCH/tree"
mkdir -p "$TREE/plugins/alpha"
cp -R "$ROOT/scripts" "$TREE/scripts"
printf 'version = "0.1.0"\n' > "$TREE/plugins/alpha/manifest.toml"
printf '[workspace.package]\nversion = "1.9.0"\n' > "$TREE/Cargo.toml"
git init -q "$TREE"
git -C "$TREE" commit -q --allow-empty -m base
git -C "$TREE" tag v1.9.0
git -C "$TREE" tag v1.10.0
HELD="$TREE/dist/released-plugins"
release() { # release <content of bravo>
    echo alpha > "$PAGE/alpha-0.1.0.rdplug"
    echo "$1" > "$PAGE/bravo-0.2.0.rdplug"
    (cd "$PAGE" && sha256sum ./*.rdplug > SHA256SUMS)
}
fetch() { run_status "$TREE/scripts/released-plugins.sh" "$@"; }
ask() { run_status "$TREE/scripts/build-plugins.sh" --list-unbumped; }

ask
expect_status "no packages: the comparison fails" 1
expect_output "naming the command" "scripts/released-plugins.sh 1.10.0"
RD_PLUGIN_PACKAGES=none ask
expect_status "unless nothing is to be compared" 0
expect_output "which it says" "compared with no released package"

# Signing asks before it builds anything; the key only has to exist.
touch "$SCRATCH/key"
printf '#!/bin/sh\necho "wasm-tools %s"\n' "$(sed -n 's/^WASM_TOOLS_VERSION="\?\([0-9.]*\)"\?.*/\1/p' "$ROOT/scripts/lib/plugin-stamp.sh")" > "$SCRATCH/bin/wasm-tools"
chmod +x "$SCRATCH/bin/wasm-tools"
RDOWNLOADER_PLUGIN_KEY="$SCRATCH/key" run_status "$TREE/scripts/build-plugins.sh"
expect_status "signing without them stops too" 1
expect_output "for the same reason" "scripts/released-plugins.sh 1.10.0"

release bravo
fetch
expect_status "the newest release is fetched" 0
expect_true "from its page" 'grep -qx "https://github.com/owner/repo/releases/download/plugins-v1.10.0/bravo-0.2.0.rdplug" "$PAGE.asked"'
expect "its packages and its version" "RELEASE alpha-0.1.0.rdplug bravo-0.2.0.rdplug 1.10.0" \
    "$(cd "$HELD" && LC_ALL=C && echo * "$(< RELEASE)")"
ask
expect_status "then the comparison runs" 0

release unsigned
fetch
expect_status "a package without a trusted signature is refused" 1
expect "and the folder stays" "bravo" "$(< "$HELD/bravo-0.2.0.rdplug")"
release bravo
echo other > "$PAGE/bravo-0.2.0.rdplug"
fetch
expect_status "so is one that is not what the release lists" 1
expect "and the folder stays" "bravo" "$(< "$HELD/bravo-0.2.0.rdplug")"
printf '%064d  ../../evil-0.1.0.rdplug\n' 0 > "$PAGE/SHA256SUMS"
fetch
expect_status "a list with a path names no package" 1
rm "$PAGE/SHA256SUMS"
fetch 1.11.0
expect_status "a release that is not there" 1
expect_output "is named" "plugins-v1.11.0 could not be read"
expect "nothing is left behind" "" "$(find "$TREE/dist" -name '.released-plugins*')"

git -C "$TREE" tag v1.11.0
ask
expect_status "after the next release the older packages do not do" 1
expect_output "which it says" "(it holds 1.10.0)"
fetch 'v1;id'
expect_status "anything but a version is refused" 2

finish_tests released-plugins
