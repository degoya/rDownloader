#!/usr/bin/env bash
#
# scripts/web-declarations.sh --check (RD-1790-01) in a scratch checkout: green while every file
# under web/src/components has its line in web/components.d.ts, red naming a component without one
# and one that is gone; it builds nothing and writes nothing.
#
#   scripts/tests/web-declarations.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

TREE="$SCRATCH/checkout"
mkdir -p "$TREE/scripts" "$TREE/web/src/components/settings" "$SCRATCH/bin"
cp "$ROOT/scripts/web-declarations.sh" "$TREE/scripts/"
printf '#!/usr/bin/env bash\ntouch "%s/built"\n' "$SCRATCH" > "$SCRATCH/bin/pnpm"
chmod +x "$SCRATCH/bin/pnpm"
export PATH="$SCRATCH/bin:$PATH"

touch "$TREE/web/src/components/AppShell.vue" "$TREE/web/src/components/settings/CardA.vue"
cat > "$TREE/web/components.d.ts" <<'DTS'
    AppShell: typeof import('./src/components/AppShell.vue')['default']
    SettingsCardA: typeof import('./src/components/settings/CardA.vue')['default']
    UTooltip: typeof import('./node_modules/@nuxt/ui/dist/runtime/components/Tooltip.vue')['default']
DTS
before="$(cksum "$TREE/web/components.d.ts")"
check() { run_status "$TREE/scripts/web-declarations.sh" --check; }

check
expect_status "every component has its line" 0
expect_output "counted without the library's" "2 components"

touch "$TREE/web/src/components/settings/CardB.vue"
check
expect_status "a new component without one" 1
expect_output "is named" "no line for web/src/components/settings/CardB.vue"
expect_output "with the command" "run scripts/web-declarations.sh"

rm "$TREE/web/src/components/settings/CardB.vue" "$TREE/web/src/components/settings/CardA.vue"
check
expect_status "a line whose component is gone" 1
expect_output "is named too" "is gone: web/src/components/settings/CardA.vue"

expect "nothing was written" "$before" "$(cksum "$TREE/web/components.d.ts")"
expect_true "and nothing built" '[[ ! -e "$SCRATCH/built" ]]'

finish_tests web-declarations
