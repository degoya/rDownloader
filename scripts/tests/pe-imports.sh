#!/usr/bin/env bash
#
# scripts/lib/pe_imports.py (RD-1590-11, copied from rMail's RM-030-006) on small PE files made
# here (lib/pe_fixture.py): the load flag and the DLLs are read, a program without the flag or with
# a DLL outside the inventory is refused, and so is what is no PE file. And both programs' builds
# set the flag, both narrow the DLL search first, and the packaging checks the flag.
#
#   scripts/tests/pe-imports.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
exe="$SCRATCH/rdownloader.exe"
fixture() { python3 -I "$ROOT/scripts/tests/lib/pe_fixture.py" "$exe" "$@"; }
check() { run_status python3 -I "$ROOT/scripts/lib/pe_imports.py" --check "$exe"; }

fixture --flags 0x800 --import KERNEL32.dll --import api-ms-win-core-synch-l1-2-0.dll --delay shell32.dll
check
expect_status "a program of System32 DLLs with the flag passes" 0
expect_output "and says what was seen" "DependentLoadFlags 0x800, 3 DLLs, all known"
run_status python3 -I "$ROOT/scripts/lib/pe_imports.py" "$exe"
expect "the listing names the flag and every DLL" \
    "$exe: DependentLoadFlags 0x800
  api-ms-win-core-synch-l1-2-0.dll
  kernel32.dll
  shell32.dll (delay-loaded)" "$output"

# refused <name> <said> <fixture's arguments...>
refused() {
    local name="$1" said="$2"
    shift 2
    fixture "$@"
    check
    expect_status "$name is refused" 1
    expect_output "$name is named" "$said"
}
refused "no flag" "DependentLoadFlags is 0x0" --import kernel32.dll
refused "another flag" "DependentLoadFlags is 0x1000" --flags 0x1000 --import kernel32.dll
refused "no load configuration" "DependentLoadFlags is 0x0" --no-config --import kernel32.dll
refused "a load configuration without the field" "DependentLoadFlags is 0x0" --short-config --flags 0x800
refused "a DLL outside System32" "imports vcruntime140.dll" --flags 0x800 --import VCRUNTIME140.dll
refused "a delay-loaded one" "imports dxcompiler.dll" --flags 0x800 --delay dxcompiler.dll
fixture --pe32 --flags 0x800 --import user32.dll
check
expect_status "a 32-bit program is read as well" 0

fixture --flags 0x800 --import kernel32.dll
head -c 1100 "$exe" > "$SCRATCH/cut" && mv "$SCRATCH/cut" "$exe"
check
expect_status "a file cut off is refused" 1
echo "no program" > "$exe"
check
expect_status "what is no PE file is refused" 1
expect_output "and says so" "no MZ header"
rm "$exe"
check
expect_status "a missing file is refused" 1
run_status python3 -I "$ROOT/scripts/lib/pe_imports.py" --check
expect_status "no file at all is a usage error" 2

for crate in rdownloader rd-capture; do
    expect_true "$crate's build sets the flag" \
        "grep -q 'rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800' '$ROOT/crates/$crate/build.rs'"
    # The first statement of main narrows the DLL search, before a runtime or a console exists.
    first="$(awk '/^fn main\(\)/ { inside = 1; next } inside && NF && $1 !~ /^\/\// { print; exit }' \
        "$ROOT/crates/$crate/src/main.rs")"
    expect_true "$crate's main narrows the DLL search first" \
        "grep -q 'search_dlls_in_system32_only' <<< '$first'"
done
expect_true "package-windows.sh checks it" \
    "grep -q 'pe_imports.py --check' '$ROOT/scripts/package-windows.sh'"

finish_tests pe-imports
