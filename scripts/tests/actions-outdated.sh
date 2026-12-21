#!/usr/bin/env bash
#
# scripts/actions-outdated.sh against a stand-in of the GitHub API on a free local port
# (RD-1600-04): a current pin behind an annotated tag; one behind a newer release of its major,
# where a pre-release, the next major and a moving `v2` or `v2.0` do not count; one whose commit
# is not its comment's tag; a branch pin behind the branch's head; and a reached rate limit, which
# is reported and exits 3 instead of passing as current. A release of the next major is a line
# for the owner's list that changes no exit code. With GH_TOKEN set the stand-in sees it
# in the header and nowhere else, and no output carries it. No network beyond 127.0.0.1.
#
#   scripts/tests/actions-outdated.sh
# shellcheck disable=SC2016  # expect_true evaluates its condition later
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/scripts/actions-outdated.sh"
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
SCRATCH="$(mktemp -d)"
server=""
cleanup() {
    [[ -z "$server" ]] || kill "$server" 2>/dev/null || true
    rm -rf "$SCRATCH"
}
trap cleanup EXIT

# A commit id that differs from the others in its first twelve characters, which the output shows.
hex() { local head; head="$(printf '%s%02x' "$2" "$1")"; printf '%s%0*d' "$head" $((40 - ${#head})) 0; }
CURRENT=$(hex 1 c) CURRENT_TAG=$(hex 2 d) OLD=$(hex 3 b) NEW=$(hex 4 b) BETA=$(hex 5 b)
NEXT=$(hex 6 b) WRONG=$(hex 7 e) TAGGED=$(hex 8 e) PINNED=$(hex 9 f) HEAD=$(hex 10 f)
TOKEN="rd-test-token-$RANDOM$RANDOM"

cat > "$SCRATCH/api.py" <<PY
import http.server, json, sys
def ref(name, sha, kind="commit"):
    return {"ref": "refs/tags/" + name, "object": {"type": kind, "sha": sha}}
ROUTES = {
    "/repos/acme/current/git/matching-refs/tags/v1": [ref("v1.2.0", "$CURRENT_TAG", "tag"), ref("v1.1.0", "$OLD")],
    "/repos/acme/current/git/tags/$CURRENT_TAG": {"object": {"type": "commit", "sha": "$CURRENT"}},
    "/repos/acme/behind/git/matching-refs/tags/v2": [ref("v2", "$NEW"), ref("v2.0", "$BETA"), ref("v2.0.0", "$OLD"), ref("v2.1.0", "$NEW"), ref("v2.2.0-beta.1", "$BETA"), ref("v20.0.0", "$NEXT")],
    "/repos/acme/current/git/matching-refs/tags/v2": [ref("v2.0.0", "$NEXT")],
    "/repos/acme/behind/git/matching-refs/tags/v3": [ref("v3", "$NEXT"), ref("v3.0.0", "$NEXT"), ref("v3.1.0-rc.1", "$BETA")],
    "/repos/acme/wrong/git/matching-refs/tags/v1": [ref("v1.0.0", "$TAGGED")],
    "/repos/acme/toolchain/branches/stable": {"commit": {"sha": "$HEAD"}},
}
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with open(sys.argv[2], "a") as log:
            log.write(self.path + " " + str(self.headers.get("Authorization")) + "\n")
        if self.path.startswith("/repos/acme/limited/"):
            self.send_response(403); self.send_header("x-ratelimit-remaining", "0"); self.end_headers()
            self.wfile.write(b'{"message": "API rate limit exceeded"}'); return
        body = ROUTES.get(self.path)
        self.send_response(404 if body is None else 200); self.end_headers()
        self.wfile.write(json.dumps(body if body is not None else {"message": "Not Found"}).encode())
    def log_message(self, *args):
        pass
server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
with open(sys.argv[1], "w") as port:
    port.write(str(server.server_port))
server.serve_forever()
PY
python3 -I "$SCRATCH/api.py" "$SCRATCH/port" "$SCRATCH/requests" &
server=$!
for _ in $(seq 50); do [[ -s "$SCRATCH/port" ]] && break; sleep 0.1; done
[[ -s "$SCRATCH/port" ]] || { echo "the stand-in API did not start" >&2; exit 1; }
RD_GITHUB_API="http://127.0.0.1:$(cat "$SCRATCH/port")"
export RD_GITHUB_API
unset GITHUB_TOKEN
export GH_TOKEN="$TOKEN"

workflow() { printf 'jobs:\n  a:\n    steps:\n'; printf '      - uses: %s\n' "$@"; }
workflow "acme/current@$CURRENT # v1.2.0" "acme/current/sub@$CURRENT # v1.2.0" > "$SCRATCH/current.yml"
workflow "acme/behind@$OLD # v2.0.0" > "$SCRATCH/behind.yml"
workflow "acme/wrong@$WRONG # v1.0.0" > "$SCRATCH/wrong.yml"
workflow "acme/toolchain@$PINNED # stable (branch; the action has no release tags)" > "$SCRATCH/branch.yml"
workflow "acme/limited@$OLD # v1.0.0" > "$SCRATCH/limited.yml"
outputs=""

run_status "$SCRIPT" "$SCRATCH/current.yml"
outputs+="$output"
expect_status "a pin on its tag's commit, annotated tag followed, is current" 0
expect_output "one pin for both paths of one action" "1 pin(s): 1 current, 0 outdated"
expect_output "a newer major is named beside a current pin, which still passes" "major: acme/current v1.2.0 -> v2.0.0"

run_status "$SCRIPT" "$SCRATCH/behind.yml"
outputs+="$output"
expect_status "a pin behind a newer release of its major" 1
expect_output "the newest release of the major and its commit" "outdated: acme/behind v2.0.0 -> v2.1.0 ($NEW)"
expect_output "the file and line that carry it" "behind.yml:4"
expect_output "a newer major is named for the owner, without changing the exit" "major: acme/behind v2.0.0 -> v3.0.0 (for the owner's list)"
expect_true "a pre-release and the next major do not count" '[[ $output != *beta* && $output != *v20* ]]'

run_status "$SCRIPT" "$SCRATCH/wrong.yml"
outputs+="$output"
expect_status "a pin that is not its comment's tag" 1
expect_output "the mismatch names both commits" "mismatch: acme/wrong v1.0.0: pinned ${WRONG:0:12}, the tag is ${TAGGED:0:12}"

run_status "$SCRIPT" "$SCRATCH/branch.yml"
outputs+="$output"
expect_status "a branch pin behind the branch's head" 1
expect_output "the branch's head" "outdated: acme/toolchain stable (branch): ${PINNED:0:12} -> ${HEAD:0:12}"

run_status "$SCRIPT" "$SCRATCH/limited.yml"
outputs+="$output"
expect_status "a reached rate limit is not an answer" 3
expect_output "the rate limit is named" "failed: acme/limited v1.0.0: rate limit reached"
expect_output "and not counted as current" "0 current, 0 outdated, 0 mismatched, 1 not answered, 0 with a newer major"

run_status "$SCRIPT" "$SCRATCH/current.yml" "$SCRATCH/limited.yml"
outputs+="$output"
expect_status "one unanswered question outweighs the current pins" 3

run_status "$SCRIPT" "$SCRATCH/behind.yml" "$SCRATCH/wrong.yml" "$SCRATCH/branch.yml" "$SCRATCH/current.yml"
outputs+="$output"
expect_output "all findings of several files at once" "4 pin(s): 1 current, 2 outdated, 1 mismatched, 0 not answered, 2 with a newer major"

workflow "./.github/actions/local" > "$SCRATCH/none.yml"
run_status "$SCRIPT" "$SCRATCH/none.yml"
outputs+="$output"
expect_status "no pinned action is an error of its own" 2

expect_true "the token reached the stand-in in the header" "grep -qxF -- '/repos/acme/behind/git/matching-refs/tags/v2 Bearer $TOKEN' '$SCRATCH/requests'"
expect_true "no requested address carries the token" "! cut -d' ' -f1 '$SCRATCH/requests' | grep -qF -- '$TOKEN'"
expect_true "no output carries the token" '[[ $outputs != *"$TOKEN"* ]]'

finish_tests "actions-outdated"
