#!/usr/bin/env bash
#
# scripts/ci-flaky.sh against a stub `gh` (RD-1580-15): the flaky warnings of the `rust` jobs of
# every ci.yml run since the newest release tag, or since a named day, one line per test with
# count, platforms, first and last day, the most frequent first; other warnings and other jobs
# are not read; an empty list and a run GitHub does not answer for are said; GitHub not
# answering at all is exit 1, a wrong call 2. It only reads: every call of gh is a GET.
#
# Pure bash and python3. check.sh runs it when scripts/ change, and under --full.
#
#   scripts/tests/ci-flaky.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

# gh: answers from $FAKE as the script's --jq would have left it — runs as `<id> <day>`, jobs as
# ids (the `rust` ones), annotations as messages (the flaky warnings).
export FAKE="$SCRATCH/fake"
mkdir -p "$FAKE" "$SCRATCH/bin"
cat > "$SCRATCH/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/gh.calls"
[[ ! -e "$FAKE/down" ]] || exit 1
url=""
for argument in "$@"; do [[ "$argument" == repos/* ]] && url="$argument"; done
case "$url" in
    repos/o/r/actions/workflows/ci.yml/runs\?*) cat "$FAKE/runs" ;;
    repos/o/r/actions/runs/*/jobs\?*) run="${url#repos/o/r/actions/runs/}"; cat "$FAKE/jobs-${run%%/*}" ;;
    repos/o/r/check-runs/*/annotations\?*) job="${url#repos/o/r/check-runs/}"; cat "$FAKE/annotations-${job%%/*}" ;;
    *) echo "fake gh: unexpected $*" >&2; exit 1 ;;
esac
GH
chmod +x "$SCRATCH/bin/gh"
export PATH="$SCRATCH/bin:$PATH" RD_PUBLIC_REPO=o/r
flaky() { rm -f "$FAKE/gh.calls"; run_status "$ROOT/scripts/ci-flaky.sh" "$@"; }
warning() { echo "$1 failed 1x and passed on retry, on $2, run $3 attempt 1 — first failure: boom"; }

# Three runs. Run 1: two rust jobs, the same test flaky on both systems and another once.
# Run 2: one job, the first test again. Run 3: no rust job at all.
printf '1 2026-11-02\n2 2026-11-20\n3 2026-11-21\n' > "$FAKE/runs"
printf '11\n12\n' > "$FAKE/jobs-1"; printf '21\n' > "$FAKE/jobs-2"; : > "$FAKE/jobs-3"
{ warning "rd-a tests::often" Linux 1; warning "rd-b tests::once" Linux 1; } > "$FAKE/annotations-11"
warning "rd-a tests::often" Windows 1 > "$FAKE/annotations-12"
warning "rd-a tests::often" Linux 2 > "$FAKE/annotations-21"

flaky --since 2026-11-01
expect_status "a list" 0
expect_output "the headline counts warnings, tests and runs" \
    "==> flaky tests of the public CI since 2026-11-01: 4 warning(s) on 2 test(s) in 3 run(s)"
expect "one line per test, the most frequent first, with platforms and days" \
    "3x  rd-a tests::often  [Linux, Windows]  2026-11-02 to 2026-11-20|1x  rd-b tests::once  [Linux]  2026-11-02 to 2026-11-02" \
    "$(grep -E '^ +[0-9]+x ' <<< "$output" | sed 's/^ *//' | paste -sd'|')"
expect_output "and says what it is" "a report, no gate"
expect_true "the runs are asked for from that day on" 'grep -q "runs?created=%3E%3D2026-11-01" "$FAKE/gh.calls"'
expect "it only reads: no call names a method, a field or a workflow to run" "" \
    "$(grep -E -- '(^| )(-X|--method|-f|-F|--field|workflow run|run rerun)( |$)' "$FAKE/gh.calls" || true)"

echo "some other warning titled flaky" >> "$FAKE/annotations-21"
flaky --since 2026-11-01
expect_output "a warning in another form is counted apart, not dropped" \
    "1 warning(s) titled flaky in another form, not counted above"

rm "$FAKE/annotations-12"
flaky --since 2026-11-01
expect_status "a job GitHub does not answer for is no failure" 0
expect_output "and is named, the list being short of it" "1 run(s) or job(s) GitHub did not answer for"

: > "$FAKE/runs"
flaky --since 2026-11-01
expect_status "no run at all" 0
expect_output "is an empty list" "0 warning(s) on 0 test(s) in 0 run(s)"

# Without --since: the day of the newest release tag of the checkout.
since="$(git -C "$ROOT" for-each-ref --sort=-creatordate --count=1 --format='%(refname:short) (%(creatordate:short))' 'refs/tags/v*')"
if [[ -n "$since" ]]; then
    flaky
    expect_output "without a day it counts from the newest release tag" "since $since:"
fi

touch "$FAKE/down"
flaky --since 2026-11-01
expect_status "GitHub not answering" 1
expect_output "says that it did not ask" "ci-flaky: not asked"
rm "$FAKE/down"

flaky --since yesterday
expect_status "a day in another form is refused" 2
flaky --bogus
expect_status "an unknown argument is refused" 2

finish_tests "ci-flaky"
