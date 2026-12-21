#!/usr/bin/env python3
"""Which pinned GitHub Actions are behind their newest release (RD-1600-04).

    actions-outdated.py <repo root> [<file.yml>...]

Reads every `uses: owner/repo[/path]@<40 hex> # <comment>` of the workflows, the composite
actions, sdk/ci/ and sdk/templates/ (or the files named), and asks the GitHub API, read only:

  * a comment `vX[.Y[.Z]]`: the newest release tag of the same major (`vX.Y.Z`, no pre-release),
    and whether the pinned commit is the one that tag of the comment points to — an annotated
    tag is followed to its commit;
  * any other comment, `stable (branch; …)` for one: a branch, whose head the pin is compared to.

Prints one line per finding — `outdated:`, `mismatch:` or `failed:` — with the files that carry
the pin, and a summary. A release of the next major is a `major:` line of its own, which changes
no exit code: a major goes to the owner as a list, as with Cargo and npm. Exit 0 when every pin is current, 1 when one is behind or does not match
its comment, 3 when a query failed: an unanswered question is never counted as current, a reached
rate limit included.

The token comes from GH_TOKEN (or GITHUB_TOKEN) and goes into the request header only: never into
an address, an argument or a message. Without one the public API answers, with its smaller
limit. RD_GITHUB_API replaces https://api.github.com (the script test's stand-in).
"""

import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request

API = os.environ.get("RD_GITHUB_API", "https://api.github.com").rstrip("/")
USES = re.compile(
    r"^\s*(?:-\s+)?uses:\s*['\"]?([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)(?:/[^@\s'\"]*)?"
    r"@([0-9a-f]{40})['\"]?\s*#\s*(\S+)")
VERSION = re.compile(r"^v(\d+)(?:\.(\d+))?(?:\.(\d+))?$")
PATTERNS = (".github/workflows/*.yml", ".github/workflows/*.yaml", ".github/actions/*/action.yml",
            ".github/actions/*/action.yaml", "sdk/ci/*.yml", "sdk/templates/**/*.yml",
            "sdk/templates/**/*.yaml")


class QueryFailed(Exception):
    """A question the API did not answer; its message names the path, never the token."""


def get(path):
    """The JSON at `path`, None for a 404."""
    request = urllib.request.Request(API + path, headers={
        "Accept": "application/vnd.github+json", "User-Agent": "rdownloader-actions-outdated"})
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if token:
        request.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return json.load(answer)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return None
        if error.code in (403, 429) and error.headers.get("x-ratelimit-remaining") == "0":
            raise QueryFailed(f"rate limit reached at {path}") from None
        raise QueryFailed(f"HTTP {error.code} at {path}") from None
    except (urllib.error.URLError, TimeoutError, ValueError) as error:
        raise QueryFailed(f"{type(error).__name__} at {path}") from None


def commit_of(repo, ref):
    """The commit a tag ref points to, annotated tags followed."""
    target = ref["object"]
    for _ in range(5):
        if target["type"] == "commit":
            return target["sha"]
        tag = get(f"/repos/{repo}/git/tags/{target['sha']}")
        if tag is None:
            raise QueryFailed(f"tag object {target['sha'][:12]} of {repo} not found")
        target = tag["object"]
    raise QueryFailed(f"tag chain of {repo} too deep")


def releases(repo, major):
    """{(x, y, z): (name, ref)} of the release tags `vX.Y.Z` of `major`. A moving `vX` or `vX.Y`
    is no release of its own and would stand for `vX.0.0`, so it is left out."""
    refs = get(f"/repos/{repo}/git/matching-refs/tags/v{major}") or []
    found = {}
    for ref in refs:
        name = ref["ref"].removeprefix("refs/tags/")
        version = VERSION.match(name)
        if version and version.group(3) is not None and int(version.group(1)) == major:
            found[tuple(int(part or 0) for part in version.groups())] = (name, ref)
    return found


def pins(root, files):
    """{(repo, sha, comment): [file:line, ...]} in file order."""
    if not files:
        listed = subprocess.run(["git", "-C", root, "ls-files", *PATTERNS],
                                capture_output=True, text=True, check=True).stdout
        files = [os.path.join(root, name) for name in listed.split()]
    found = {}
    for path in files:
        with open(path, encoding="utf-8") as handle:
            for number, line in enumerate(handle, 1):
                match = USES.match(line)
                if match:
                    shown = os.path.relpath(path, root)
                    found.setdefault(match.groups(), []).append(f"{shown}:{number}")
    return found


def next_major(repo, comment):
    """The newest release of the major after the pinned one, or None."""
    version = VERSION.match(comment)
    if not version:
        return None
    tags = releases(repo, int(version.group(1)) + 1)
    return tags[max(tags)][0] if tags else None


def check(repo, sha, comment):
    """('current'|'outdated'|'mismatch', detail)."""
    version = VERSION.match(comment)
    if not version:
        branch = get(f"/repos/{repo}/branches/{comment}")
        if branch is None:
            return "mismatch", f"{repo}: no branch `{comment}`"
        head = branch["commit"]["sha"]
        if head != sha:
            return "outdated", f"{repo} {comment} (branch): {sha[:12]} -> {head[:12]}"
        return "current", f"{repo} {comment} (branch)"
    tags = releases(repo, int(version.group(1)))
    pinned = tuple(int(part or 0) for part in version.groups())
    if pinned not in tags:
        return "mismatch", f"{repo}: no tag {comment}"
    tagged = commit_of(repo, tags[pinned][1])
    if tagged != sha:
        return "mismatch", f"{repo} {comment}: pinned {sha[:12]}, the tag is {tagged[:12]}"
    newest = max(tags)
    if newest > pinned:
        name, ref = tags[newest]
        return "outdated", f"{repo} {comment} -> {name} ({commit_of(repo, ref)})"
    return "current", f"{repo} {comment}"


def main(argv):
    root = argv[1] if len(argv) > 1 else "."
    found = pins(root, argv[2:])
    if not found:
        print("no pinned action found", file=sys.stderr)
        return 2
    counts = {"current": 0, "outdated": 0, "mismatch": 0, "failed": 0}
    majors = 0
    for (repo, sha, comment), places in found.items():
        try:
            state, detail = check(repo, sha, comment)
            major = next_major(repo, comment) if state != "mismatch" else None
        except QueryFailed as error:
            state, detail, major = "failed", f"{repo} {comment}: {error}", None
        counts[state] += 1
        if state != "current":
            print(f"{state}: {detail}")
            for place in places:
                print(f"    {place}")
        if major:
            majors += 1
            print(f"major: {repo} {comment} -> {major} (for the owner's list)")
    print(f"{len(found)} pin(s): {counts['current']} current, {counts['outdated']} outdated, "
          f"{counts['mismatch']} mismatched, {counts['failed']} not answered, {majors} with a newer major")
    if counts["failed"]:
        return 3
    return 1 if counts["outdated"] or counts["mismatch"] else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
