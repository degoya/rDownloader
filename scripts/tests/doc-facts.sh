#!/usr/bin/env bash
#
# scripts/lib/doc-facts.py (RD-140-24) against a small tree built in a temp directory: a workspace
# version, two plugins with a manifest and a library without one, the WIT package line, a
# two-tool MCP policy table, every repository anchor and a five-page wiki. It moves each source in
# turn — the version, the plugin count, the contract, the MCP tool count — and wants --check to name the stale places and the write to fix exactly
# those; a reworded sentence has to be a refusal, not a pass. --wiki-only writes the wiki alone.
#
# Pure python3 and bash: it runs in a second. check.sh runs it when scripts/lib/ or scripts/tests/
# change, and under --full.
#
#   scripts/tests/doc-facts.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/lib/doc-facts.py"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
TREE="$SCRATCH/repo"
WIKI="$SCRATCH/wiki"

# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
# shellcheck disable=SC2034  # `status` is read inside the eval of expect()
run() { python3 "$SCRIPT" "$TREE" "$@" > "$SCRATCH/out" 2>&1 && status=0 || status=$?; }
has() { grep -qF -- "$2" "$1"; }

mkdir -p "$TREE/docs" "$TREE/sdk" "$TREE/crates/rd-plugin-api/wit" "$TREE/crates/rd-api-mcp/src" \
    "$TREE/plugins/a" "$TREE/plugins/b" "$TREE/plugins/common" "$TREE/plugins/example-a" \
    "$WIKI/plugins" "$WIKI/integrations" "$WIKI/reference" "$WIKI/operating"
printf '[workspace]\nmembers = []\n\n[workspace.package]\nedition = "2024"\nversion = "1.3.1"\n\n[workspace.dependencies]\nx = { version = "9.9.9" }\n' \
    > "$TREE/Cargo.toml"
printf 'package rdownloader:plugin@0.9.0;\n' > "$TREE/crates/rd-plugin-api/wit/rdownloader.wit"
# Neither the constructor above the table, a commented-out row nor the table after it is a tool.
cat > "$TREE/crates/rd-api-mcp/src/policy.rs" <<'EOF'
const fn tool(tool: &'static str, path: &'static str, method: Method) -> ToolPolicy {
    ToolPolicy { tool, path, method }
}

#[rustfmt::skip]
pub const TOOL_POLICY: &[ToolPolicy] = &[
    tool("add_downloads", "/api/v1/downloads", Method::POST),
    // tool("not_a_tool", "/api/v1/nothing", Method::GET),
    tool("list_downloads", "/api/v1/downloads", Method::GET),
];

pub const TOOL_ALSO_REACHES: &[(&str, &str, Method)] = &[
    ("add_downloads", "/api/v1/collector/batches", Method::POST),
];
EOF
touch "$TREE/plugins/a/manifest.toml" "$TREE/plugins/b/manifest.toml" "$TREE/plugins/common/Cargo.toml"
# An example has a manifest and is not bundled (RD-150-20): the count stays 2.
touch "$TREE/plugins/example-a/manifest.toml"
cat > "$TREE/docs/feature-list.md" <<'EOF'
# Features

> As of September 20, 2026 · Source version 1.3.1. This document describes only features.

| Bundled plugins | 2 signed WebAssembly components |

- Versioned WIT interface `rdownloader:plugin@0.9.0` with manifest version 3.
- 2 tools: everything the interface does except what is deliberately kept out.

| Current project version | 1.3.1 |
EOF
printf 'Carrying it would make all 2\nsigned components stale. The contract moved to `rdownloader:plugin@0.7.0` once.\n\n- WIT version: the plugin package is `rdownloader:plugin@0.9.0`.\n' \
    > "$TREE/docs/plugins.md"
printf -- '- **Plugins** — WIT interface `rdownloader:plugin@0.9.0`.\n\nThe endpoint exposes 2 tools. Downloads first.\n' \
    > "$TREE/docs/development.md"
printf 'Built against the versioned contract `rdownloader:plugin@0.9.0`, for every extension point.\n' > "$TREE/README.md"
printf 'The current package is `rdownloader:plugin@0.9.0` (RD-130-11).\n' > "$TREE/sdk/README.md"
printf '| Bundled plugins | 2 signed WebAssembly components |\n' > "$WIKI/home.md"
printf 'The contract is the WIT package `rdownloader:plugin@0.9.0`.\n' > "$WIKI/plugins/overview.md"
printf '# MCP server\n\nIt exposes **2 tools**.\n' > "$WIKI/integrations/mcp-server.md"
printf 'Through the built-in MCP server, 2\ntools — everything the interface can do.\n' > "$WIKI/reference/faq.md"
SYNOLOGY="$WIKI/operating/synology.md"
printf '# Synology NAS\n\n```yaml\n    image: ghcr.io/degoya/rdownloader:v1.3.1\n```\n\nThe tag is a release version (`vX.Y.Z`); `:latest` follows the newest.\n' \
    > "$SYNOLOGY"
cp -R "$TREE" "$SCRATCH/pristine"

run --check --wiki "$WIKI"
expect_true "a current tree passes, wiki included" '[[ $status -eq 0 ]] && has "$SCRATCH/out" "doc facts current: version 1.3.1, 2 plugins, 2 MCP tools, rdownloader:plugin@0.9.0 (with the wiki)"'

sed -i 's/^version = "1.3.1"/version = "1.4.0"/' "$TREE/Cargo.toml"
run --check
expect_true "a moved version is named with its place" '[[ $status -eq 1 ]] && has "$SCRATCH/out" "docs/feature-list.md:3: version is 1.3.1, the source says 1.4.0" && has "$SCRATCH/out" "docs/feature-list.md:10: version is 1.3.1, the source says 1.4.0"'
expect "and the run ends with the count and what to run, not in a traceback (RD-1640-09)" \
    "2 stale value(s) — run scripts/doc-facts.sh" "$(tail -1 "$SCRATCH/out")"
# RD-1650-23: the image tag of the Synology page is the version of the release.
run --check --wiki "$WIKI"
expect_true "a Synology page that names another version stops the release" '[[ $status -eq 1 ]] && has "$SCRATCH/out" "$SYNOLOGY:4: version is 1.3.1, the source says 1.4.0"'
expect_true "check writes nothing" 'diff -rq "$SCRATCH/pristine/docs" "$TREE/docs" > /dev/null'
run --date 2026-10-02
expect_true "the write sets version and date together" '[[ $status -eq 0 ]] && has "$TREE/docs/feature-list.md" "> As of October 2, 2026 · Source version 1.4.0. This document" && has "$TREE/docs/feature-list.md" "| Current project version | 1.4.0 |"'
run --date 2026-10-09
expect_true "a second write changes nothing, the date included" '[[ $status -eq 0 ]] && has "$SCRATCH/out" "0 file(s) changed" && has "$TREE/docs/feature-list.md" "As of October 2, 2026"'
expect_true "a dependency version is not the workspace version" '! has "$SCRATCH/out" "9.9.9"'

# A pre-release is the source version with its suffix, and the stable release after it moves it on.
sed -i 's/^version = "1.4.0"/version = "1.5.0-beta.1"/' "$TREE/Cargo.toml"
run --date 2026-10-05
expect_true "a beta is written with its suffix" '[[ $status -eq 0 ]] && has "$TREE/docs/feature-list.md" "> As of October 5, 2026 · Source version 1.5.0-beta.1. This document"'
run --check --wiki "$WIKI"
expect_true "a beta leaves the Synology page on the last stable release" '[[ $status -eq 0 ]] && has "$SYNOLOGY" ":v1.3.1"'
run --check
expect_true "and the anchor still matches it" '[[ $status -eq 0 ]] && has "$SCRATCH/out" "doc facts current: version 1.5.0-beta.1"'
sed -i 's/^version = "1.5.0-beta.1"/version = "1.5.0"/' "$TREE/Cargo.toml"
run --check
expect_true "the stable release after the beta is a moved version" '[[ $status -eq 1 ]] && has "$SCRATCH/out" "version is 1.5.0-beta.1, the source says 1.5.0"'
run --date 2026-10-12
expect_true "and is written over it" '[[ $status -eq 0 ]] && has "$TREE/docs/feature-list.md" "> As of October 12, 2026 · Source version 1.5.0. This document"'

run --check --wiki-only "$WIKI" --version 1.6.0
expect_true "the wiki pass names the release it is written for" '[[ $status -eq 1 ]] && has "$SCRATCH/out" "$SYNOLOGY:4: version is 1.3.1, the source says 1.6.0"'
run --wiki-only "$WIKI" --version 1.6.0
expect_true "and writes that version, before the workspace carries it" '[[ $status -eq 0 ]] && has "$SYNOLOGY" "image: ghcr.io/degoya/rdownloader:v1.6.0" && has "$SYNOLOGY" "release version (\`vX.Y.Z\`)"'
run --wiki "$WIKI"
expect_true "the write takes the workspace's version otherwise" '[[ $status -eq 0 ]] && has "$SYNOLOGY" ":v1.5.0"'
for arguments in "--version 1.6.0" "--wiki $WIKI --version 1.6.0" "--wiki-only $WIKI --version 1.6" "--wiki-only $WIKI --version"; do
    # shellcheck disable=SC2086  # several arguments on purpose
    run $arguments
    expect_true "refused: $arguments" '[[ $status -eq 2 ]]'
done
sed -i 's/rdownloader:v1.5.0/rdownloader:latest/' "$SYNOLOGY"
run --check --wiki "$WIKI"
expect_true "a Synology page without a version is a refusal" '[[ $status -eq 2 ]] && has "$SCRATCH/out" "$SYNOLOGY: no match for the anchor"'
sed -i 's/rdownloader:latest/rdownloader:v1.5.0/' "$SYNOLOGY"

mkdir -p "$TREE/plugins/c" && touch "$TREE/plugins/c/manifest.toml"
run --check --wiki "$WIKI"
expect_true "a new plugin is named in every place that counts, wrapped lines included" '[[ $status -eq 1 ]] && has "$SCRATCH/out" "docs/feature-list.md:5: plugins is 2, the source says 3" && has "$SCRATCH/out" "docs/plugins.md:1: plugins is 2" && has "$SCRATCH/out" "$WIKI/home.md:1: plugins is 2"'

expect "with the wiki, the command that writes it as well" \
    "3 stale value(s) — run scripts/doc-facts.sh --wiki $WIKI" "$(tail -1 "$SCRATCH/out")"

printf 'package rdownloader:plugin@0.10.0;\n' > "$TREE/crates/rd-plugin-api/wit/rdownloader.wit"
run --wiki "$WIKI"
expect_true "the write takes the contract everywhere it is stated" '[[ $status -eq 0 ]] && has "$TREE/README.md" "@0.10.0" && has "$TREE/sdk/README.md" "@0.10.0" && has "$TREE/docs/development.md" "@0.10.0" && has "$TREE/docs/feature-list.md" "@0.10.0" && has "$WIKI/plugins/overview.md" "@0.10.0"'
expect_true "a historical mention is not an anchor" 'has "$TREE/docs/plugins.md" "moved to \`rdownloader:plugin@0.7.0\` once" && has "$TREE/docs/plugins.md" "package is \`rdownloader:plugin@0.10.0\`"'
expect_true "the count moved with it, the wrapped line intact" 'has "$TREE/docs/plugins.md" "all 3" && has "$TREE/docs/feature-list.md" "| Bundled plugins | 3 signed" && has "$WIKI/home.md" "| 3 signed"'
run --check --wiki "$WIKI"
expect_true "check after the write exits 0" '[[ $status -eq 0 ]]'

sed -i 's|^];$|    tool("pause_downloads", "/api/v1/downloads/bulk", Method::POST),\n];|' \
    "$TREE/crates/rd-api-mcp/src/policy.rs"
run --check --wiki "$WIKI"
expect_true "a new MCP tool is named in every place that states the count, wrapped lines included" '[[ $status -eq 1 ]] && has "$SCRATCH/out" "docs/development.md:3: mcp_tools is 2, the source says 3" && has "$SCRATCH/out" "docs/feature-list.md:8: mcp_tools is 2, the source says 3" && has "$SCRATCH/out" "$WIKI/integrations/mcp-server.md:3: mcp_tools is 2, the source says 3" && has "$SCRATCH/out" "$WIKI/reference/faq.md:1: mcp_tools is 2, the source says 3"'
run --wiki "$WIKI"
expect_true "the write takes the MCP count everywhere, the rest of each sentence intact" '[[ $status -eq 0 ]] && has "$TREE/docs/development.md" "The endpoint exposes 3 tools. Downloads first." && has "$TREE/docs/feature-list.md" "- 3 tools: everything" && has "$WIKI/integrations/mcp-server.md" "It exposes **3 tools**." && has "$WIKI/reference/faq.md" "Through the built-in MCP server, 3"'
run --check --wiki "$WIKI"
expect_true "check after the MCP write exits 0" '[[ $status -eq 0 ]] && has "$SCRATCH/out" "3 MCP tools"'
sed -i 's/It exposes \*\*3 tools\*\*/It offers **3 tools**/' "$WIKI/integrations/mcp-server.md"
run --check --wiki "$WIKI"
expect_true "a reworded MCP sentence is a refusal naming the wiki page" '[[ $status -eq 2 ]] && has "$SCRATCH/out" "$WIKI/integrations/mcp-server.md: no match for the anchor"'
sed -i 's/It offers/It exposes/' "$WIKI/integrations/mcp-server.md"

# --wiki-only (RD-1270-16): the facts come from the tree, but only the wiki is written or read.
printf 'package rdownloader:plugin@0.11.0;\n' > "$TREE/crates/rd-plugin-api/wit/rdownloader.wit"
cp "$TREE/README.md" "$SCRATCH/readme.before"
run --check --wiki-only "$WIKI"
expect_true "--wiki-only --check names the stale wiki and leaves the tree out" '[[ $status -eq 1 ]] && has "$SCRATCH/out" "$WIKI/plugins/overview.md" && ! has "$SCRATCH/out" "README.md:"'
expect "and names its own option" "1 stale value(s) — run scripts/doc-facts.sh --wiki-only $WIKI" \
    "$(tail -1 "$SCRATCH/out")"
run --wiki-only "$WIKI"
expect_true "--wiki-only writes the wiki" '[[ $status -eq 0 ]] && has "$WIKI/plugins/overview.md" "@0.11.0"'
expect_true "and no file of the tree" 'cmp -s "$TREE/README.md" "$SCRATCH/readme.before" && has "$TREE/README.md" "@0.10.0"'
run --check --wiki-only "$WIKI"
expect_true "the wiki alone is current although the tree is stale" '[[ $status -eq 0 ]] && has "$SCRATCH/out" "(the wiki only)"'
run --check --wiki "$WIKI" --wiki-only "$WIKI"
expect_true "--wiki and --wiki-only together are refused" '[[ $status -eq 2 ]]'
run --check --wiki-only
expect_true "--wiki-only without its directory is refused" '[[ $status -eq 2 ]]'
run --wiki "$WIKI"
expect_true "the tree is written again" '[[ $status -eq 0 ]] && has "$TREE/README.md" "@0.11.0"'

# An argument it does not know is refused before anything is written (RD-1480-14, PLAN-10): the
# call that reads nothing of it used to write the documentation.
printf 'package rdownloader:plugin@0.12.0;\n' > "$TREE/crates/rd-plugin-api/wit/rdownloader.wit"
cp "$TREE/README.md" "$SCRATCH/readme.before"
for arguments in --chekc -x "--wiki $WIKI extra" "--date" "--wiki --check"; do
    # shellcheck disable=SC2086  # several arguments on purpose
    run $arguments
    expect_true "refused: $arguments" '[[ $status -eq 2 ]]'
done
run --help
expect_true "--help prints the usage" '[[ $status -eq 0 ]] && has "$SCRATCH/out" "--wiki-only DIR"'
"$ROOT/scripts/doc-facts.sh" --help > "$SCRATCH/out" 2>&1 && status=0 || status=$?
expect_true "through the script as well" '[[ $status -eq 0 ]] && has "$SCRATCH/out" "doc-facts"'
expect_true "and none of them wrote" 'cmp -s "$TREE/README.md" "$SCRATCH/readme.before"'
run
expect_true "the same tree without an argument is written" '[[ $status -eq 0 ]] && has "$TREE/README.md" "@0.12.0"'

sed -i 's/the versioned contract/the contract/' "$TREE/README.md"
run --check
expect_true "a reworded sentence is a refusal naming the file" '[[ $status -eq 2 ]] && has "$SCRATCH/out" "README.md: no match for the anchor"'

finish_tests doc-facts
