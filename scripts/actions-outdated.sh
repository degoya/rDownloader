#!/usr/bin/env bash
#
# Which pinned GitHub Actions are behind their newest release, or do not match the tag their
# comment names (RD-1600-04). For every `uses: owner/repo@<40 hex> # vX.Y.Z` in .github/workflows/,
# .github/actions/*/, sdk/ci/ and sdk/templates/ it asks the GitHub API, read only, for the newest
# release of the same major, and whether the pinned commit is the one the commented tag resolves
# to (annotated tags followed); a pin to a branch (`# stable (branch; …)`) is compared to the
# branch's head. Each finding is printed with the files and lines that carry the pin.
#
# It reaches the network, so neither check.sh nor --preflight runs it: the release skill does,
# before the release branch (step 1), and what it finds goes on `chore/deps-X.Y`. Its test runs
# it against a stand-in of the API (scripts/tests/actions-outdated.sh).
#
# GH_TOKEN (or GITHUB_TOKEN), when set, raises the rate limit; it goes into the request header
# only, never into an address, an argument or a message. Without it the public API answers.
#
# Usage:
#   scripts/actions-outdated.sh                 # every workflow, action and SDK copy
#   scripts/actions-outdated.sh <file.yml>...   # these files
#
# Exit: 0 every pin current, 1 a pin behind or not matching its comment, 3 a query not answered
# (a reached rate limit too: it is reported, never counted as current), 2 no pin found.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec python3 -I -B "$ROOT/scripts/lib/actions-outdated.py" "$ROOT" "$@"
