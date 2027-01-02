#!/usr/bin/env bash
#
# Regenerates the frontend's unplugin declarations, web/components.d.ts and web/auto-imports.d.ts.
# Only a vite build writes them, and nothing in a wave builds the frontend before the release:
# a worktree's web/dist is a link into the main checkout, so `check.sh --full` there builds no
# frontend, and a component a branch added stayed out of components.d.ts until the package build
# refused the tree on development (QueueColumnHeader in 1.9.1, UsenetQuotaEditor in 1.10).
# integrate.sh runs this among its generators, so the declarations go into the generated commit.
#
# The build goes into a directory of its own, never web/dist, which may be the main checkout's.
#
# --check builds nothing and writes nothing: it holds components.d.ts to the files under
# web/src/components, one line each. check.sh's web half runs it, because 1.78.0's release chain
# stopped at a component whose line no check had missed (RD-1790-01).
#
# Usage: scripts/web-declarations.sh [<out-dir>]    (default: a temporary directory, removed after)
#        scripts/web-declarations.sh --check
set -euo pipefail

cd "$(dirname "$0")/.."
if [[ "${1:-}" == --check ]]; then
    declared="$(grep -oE "'\./src/components/[^']+\.vue'" web/components.d.ts | tr -d "'" | LC_ALL=C sort -u)" || true
    present="$(cd web && find ./src/components -name '*.vue' | LC_ALL=C sort -u)"
    if [[ "$declared" != "$present" ]]; then
        LC_ALL=C comm -13 <(printf '%s\n' "$declared") <(printf '%s\n' "$present") \
            | sed '/^$/d; s|^\./|!! web/components.d.ts has no line for web/|' >&2
        LC_ALL=C comm -23 <(printf '%s\n' "$declared") <(printf '%s\n' "$present") \
            | sed '/^$/d; s|^\./|!! web/components.d.ts names a component that is gone: web/|' >&2
        echo "   run scripts/web-declarations.sh and commit what it writes" >&2
        exit 1
    fi
    echo "    $(wc -l <<< "$present") components, each with its line in web/components.d.ts"
    exit 0
fi
out="${1:-}"
if [[ -z "$out" ]]; then
    out="$(mktemp -d)"
    trap 'rm -rf "$out"' EXIT
fi
log="$out.log"
if ! pnpm --dir web exec vite build --outDir "$out" --emptyOutDir > "$log" 2>&1; then
    echo "!! the frontend build failed — $log" >&2
    exit 1
fi
rm -f "$log"
if git diff --quiet -- web/components.d.ts web/auto-imports.d.ts; then
    echo "    web declarations: current"
else
    echo "    web declarations: regenerated"
    git diff --stat -- web/components.d.ts web/auto-imports.d.ts | sed 's/^/    /'
fi
