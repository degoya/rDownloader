#!/usr/bin/env python3
"""Holds the sources rDownloader learned from to being named (RD-1730-02).

    named-sources.py <checkout> [<list>]

Each entry of scripts/named-sources.txt is `<our file> | <project> | <their file> | <licence>`:
the first 40 lines of our file name project, file and licence, and NOTICE names project and file.
A missing file is a finding too, so a part that moves takes its entry along. Prints one line per
finding and exits 1 when there is any, 0 otherwise.
"""

import pathlib
import sys

HEAD_LINES = 40


def main(argv):
    if len(argv) not in (2, 3):
        print("usage: named-sources.py <checkout> [<list>]", file=sys.stderr)
        return 2
    checkout = pathlib.Path(argv[1])
    listing = pathlib.Path(argv[2]) if len(argv) == 3 else checkout / "scripts/named-sources.txt"
    notice_file = checkout / "NOTICE"
    notice = notice_file.read_text(encoding="utf-8") if notice_file.is_file() else ""
    findings, entries = [], 0
    for number, line in enumerate(listing.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        parts = [part.strip() for part in line.split(" | ")]
        if len(parts) != 4 or not all(parts):
            findings.append(f"{listing}:{number}: not '<our file> | <project> | <their file> | <licence>'")
            continue
        entries += 1
        path, project, source, licence = parts
        if not (checkout / path).is_file():
            findings.append(f"{listing}:{number}: {path} is not there")
            continue
        head = "\n".join((checkout / path).read_text(encoding="utf-8").splitlines()[:HEAD_LINES])
        missing = [name for name in (project, source, licence) if name not in head]
        if missing:
            findings.append(f"{path}: its head does not name {', '.join(missing)}")
        missing = [name for name in (project, source) if name not in notice]
        if missing:
            findings.append(f"NOTICE: does not name {', '.join(missing)} ({path})")
    if not entries:
        findings.append(f"{listing}: no entries")
    print("\n".join(findings), end="\n" if findings else "")
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
