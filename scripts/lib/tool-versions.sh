# shellcheck shell=bash
#
# The development tools' versions, one source each (RD-1280-12). Rust is rust-toolchain.toml's
# `channel`, wasm-tools is WASM_TOOLS_VERSION in lib/plugin-stamp.sh (it decides the components'
# bytes), Node's floor is `engines.node` in web/package.json (pnpm reads it); the rest are pinned
# here. Scripts source this file; a workflow cannot, so every copy in .github/ and sdk/ci/ is held
# to these values by `scripts/tool-versions.sh --check`, which `check.sh --preflight` and CI's
# `supply-chain` job run. docs/development.md ("Tool versions") is the one prose list, and the
# check holds it too.
#
#   source "$ROOT/scripts/lib/tool-versions.sh"
#   echo "$RD_NEXTEST_VERSION"
#   rd_rust_version "$ROOT"          # 1.100.1
#   rd_wasm_tools_pin "$ROOT"        # 1.261.0
#   rd_node_floor "$ROOT"            # 26.15.1

# shellcheck disable=SC2034  # read by the scripts that source this file
RD_NEXTEST_VERSION="0.9.146"
# shellcheck disable=SC2034
RD_SQLX_CLI_VERSION="0.9.0"
# shellcheck disable=SC2034
RD_CARGO_XWIN_VERSION="0.23.1"
# CI downloads both linters and checks them against these SHA-256 (scripts/ci-tools.sh linters).
# shellcheck disable=SC2034
RD_SHELLCHECK_VERSION="0.12.0"
# shellcheck disable=SC2034
RD_SHELLCHECK_SHA256="28827970d4166f58329182a0593f506ea54b40e34f18414ff43392baff9dc754"
# shellcheck disable=SC2034
RD_ACTIONLINT_VERSION="1.7.12"
# shellcheck disable=SC2034
RD_ACTIONLINT_SHA256="8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8"
# The 7-Zip rd-postprocess' live archive test runs (scripts/ci-tools.sh seven-zip).
# shellcheck disable=SC2034
RD_SEVEN_ZIP_VERSION="25.01"
# shellcheck disable=SC2034
RD_SEVEN_ZIP_SHA256="4ca3b7c6f2f67866b92622818b58233dc70367be2f36b498eb0bdeaaa44b53f4"
# The unrar of rd-postprocess' live RAR test (scripts/ci-tools.sh unrar, RD-1490-05): Debian 13's
# non-free package, the version its archive carries; the test run's only, never image or package.
# shellcheck disable=SC2034
RD_UNRAR_DEBIAN_VERSION="7.1.8-1"
# shellcheck disable=SC2034
RD_UNRAR_DEBIAN_SNAPSHOT="20250627T143139Z"
# shellcheck disable=SC2034
RD_UNRAR_SHA256="ad50191c24ef8334ce4f12ac8a11c30faa773651215966d868c3b7c24e1f73f6"

# The Rust toolchain checkout $1 pins: rust-toolchain.toml's `channel`.
rd_rust_version() {
    sed -n 's/^channel = "\(.*\)"$/\1/p' "$1/rust-toolchain.toml" | head -n 1
}

# The wasm-tools checkout $1 pins: WASM_TOOLS_VERSION in scripts/lib/plugin-stamp.sh.
rd_wasm_tools_pin() {
    sed -n 's/^WASM_TOOLS_VERSION="\(.*\)"$/\1/p' "$1/scripts/lib/plugin-stamp.sh" | head -n 1
}

# The lowest Node checkout $1 supports: `engines.node` (`>=X.Y.Z`) in web/package.json. jsdom, the
# web tests' environment, accepts Node 26 from `26.0.0` (RD-1300-05, RD-1470-02); 26.15.1 fixes
# CVE-2026-143945 in JSON.parse (RD-1590-12), and setup-web refuses a Node below it.
rd_node_floor() {
    sed -n 's/^ *"node": ">=\([0-9.]*\)",\{0,1\}$/\1/p' "$1/web/package.json" | head -n 1
}
