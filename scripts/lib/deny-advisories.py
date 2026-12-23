"""Reads `cargo deny --format json check advisories` for scripts/supply-chain.sh.

    deny-advisories.py <file with its output> <its exit status>

cargo-deny ends with 1 for an open advisory and for a database it could not fetch alike. Here the
first is 1, one line per advisory with number, crate and fixed version; the second is 2, with
cargo-deny's own reason. A run that ended well without its summary said nothing, which is 2 as well.
"""

import json
import os
import pathlib
import re
import sys
import tomllib


def main(path, status):
    findings, warnings, errors, summary = [], [], [], False
    with open(path, encoding="utf-8", errors="replace") as lines:
        for line in filter(str.strip, lines):
            try:
                entry = json.loads(line)
                kind, fields = entry["type"], entry["fields"]
            except (ValueError, KeyError, TypeError):
                errors.append(line.strip())
                continue
            if kind == "summary":
                summary = True
            elif kind == "log" and fields.get("level") == "ERROR":
                errors.append(" ".join(fields.get("message", "").split()))
            elif kind == "diagnostic":
                (findings if fields.get("severity") == "error" else warnings).append(described(fields))
    for finding in findings:
        print(f"!! {finding}")
    for warning in warnings:
        print(f"-- warning: {warning}")
    if findings:
        print(f"==> {len(findings)} open advisory finding(s) for the crates")
        return 1
    if status != 0 or not summary:
        print("supply-chain: the crates' advisories were not checked, cargo-deny gave no answer "
              f"(exit {status}):", file=sys.stderr)
        for error in errors or ["it said nothing"]:
            print(f"    {error}", file=sys.stderr)
        return 2
    print("==> no open advisory for the crates")
    return 0


def described(fields):
    """`crate <name> <version>: <number> <title>; <what fixes it>; <address>`."""
    advisory = fields.get("advisory") or {}
    span = next((label["span"] for label in fields.get("labels") or [] if label.get("span")), "")
    crate = " ".join(span.split()[:2]) or advisory.get("package", "?")
    identity = advisory.get("id")
    parts = [f"crate {crate}: {identity or fields.get('code') or '?'} "
             + " ".join((fields.get("message") or "").split())]
    if identity:
        parts += [fixed_in(advisory, fields.get("notes") or []),
                  f"https://rustsec.org/advisories/{identity}"]
    return "; ".join(parts)


def fixed_in(advisory, notes):
    """The versions that fix an advisory, and what holds the crate back.

    cargo-deny names them in its note "Solution:", but not where a dependent's requirement keeps the
    crate on the old version. So they are read from the advisory in the database it fetched.
    """
    home = pathlib.Path(os.environ.get("CARGO_HOME") or pathlib.Path.home() / ".cargo")
    place = f"advisory-dbs/*/{advisory.get('collection')}/{advisory.get('package')}/{advisory['id']}.md"
    said = next((" ".join(note.split()) for note in notes if note.startswith("Solution: ")),
                "the fixed version is in the advisory")
    for file in home.glob(place):
        head = re.match(r"```toml\n(.*?)\n```", file.read_text(encoding="utf-8"), re.DOTALL)
        try:
            patched = tomllib.loads(head[1])["versions"]["patched"] if head else None
        except (tomllib.TOMLDecodeError, KeyError):
            patched = None
        if patched is not None:
            said = "fixed in " + " or ".join(patched) if patched else "no fixed version"
    held = [note for at, note in enumerate(notes)
            if any("preclude updating" in earlier for earlier in notes[:at]) and " = " in note
            and not note.startswith(" ")]
    return said + (f", held back by {', '.join(held)}" if held else "")


if __name__ == "__main__":
    sys.exit(main(sys.argv[1], int(sys.argv[2])))
