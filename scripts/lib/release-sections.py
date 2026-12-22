#!/usr/bin/env python3
"""Every released section of CHANGELOG.md and RELEASE-NOTES.md as its release left it
(RD-1220-01).

    release-sections.py <repo>

A section of version X.Y.Z — `## [X.Y.Z] - date` in CHANGELOG.md, `## X.Y.Z` in RELEASE-NOTES.md —
is compared with the same section in the file at the tag vX.Y.Z, which is the release commit.
A difference is what a merge across a release does when it puts a branch's new entries into the
section the release made of [Unreleased] (1.21: three entries inside [1.20.0]); the rd-changelog
merge driver prevents it, this names what got past it. Read alike: a job file's path in the archive
and the path it had before, since scripts/archive-jobs.sh rewrites every mention of a job
it archives, released sections included.

ACCEPTED pins the sections that already differed when this check came, by the digest of their
text now — entries that landed in a released section before 1.21 and stay where they are (no
history is rewritten). It grows only by a deliberate rewording with its reason beside it, such as
the ones for the public export (RD-1600-07, RD-1620-23); a further change to one of them is named all the same.

A version whose tag this clone does not have is skipped (CI checks out without tags), and so is a
file the tag does not have yet. Prints every finding; exit 1 while there is any.
"""

import difflib
import hashlib
import re
import subprocess
import sys

# The jobs directory as a path mention names it (scripts/archive-jobs.sh).
JOBS = "/".join(("roadmap", "jobs", ""))

FILES = (("CHANGELOG.md", re.compile(r"^## \[(\d[^\]]*)\]")),
         ("RELEASE-NOTES.md", re.compile(r"^## (\d\S*)\s*$")))
ACCEPTED = {
    # Three corrections reported after 1.0.1 and a manifest change, added after the tag.
    # ... and its references to the internal planning reworded (RD-1600-07).
    ("CHANGELOG.md", "1.0.1"): "819043d7ba02da1e5041673560b8a9a187f79994e8a867f5a19a11ded338e4bb",
    # A link to docs/postprocessing.md became a code span (the public export has no docs/).
    ("CHANGELOG.md", "1.0.5"): "ffd1711ca84db52262e52e986aa3edfa48c60e13ae84c0a0994dd5839315b7d3",
    # The setup wizard's bundled services (RD-180-14), entered after the tag.
    ("CHANGELOG.md", "1.8.0-beta.1"): "6b5e406bf415390a274eab7b229299efaa720f819ec092f29dd51d266a26326b",
    # The MCP tool count fix of doc-facts.py, entered after the tag.
    ("CHANGELOG.md", "1.18.0"): "7c60b3460a83753af713970cf7d4cb03022bc23a5ee077a986c1f1f6145e2221",
    # References to the internal planning reworded for the public export, the sense unchanged
    # (RD-1600-07): a job file named by its id, the working card and the jobs index by name.
    ("CHANGELOG.md", "1.0.6"): "dbfea494ed5ef2e2bd8cbd3ff94cced8e3b81e13c8541969746b338dc0e7793b",
    ("CHANGELOG.md", "1.0.7"): "da86d6dd4fc7a8b9f9f72fedf421ebd79434937149d17a232af3e831c621be19",
    ("CHANGELOG.md", "1.0.8"): "23abe995c730435a59906a85a4594f02a122764613d58528305e0b50a7c309a1",
    ("CHANGELOG.md", "1.0.9"): "284efb03f0baed5a9d27df441e818e1efdd65c342e39c12cff680b1055d98cbd",
    ("CHANGELOG.md", "1.1.0"): "dc3463c03278797dba5cb2b142f6320177fda26a389b6ad874f54eefd977fea6",
    ("CHANGELOG.md", "1.2.0"): "58beb093b775429b3eaaf08fadd5e8456fbb16d5c9915866c20e27844c6e6a31",
    ("CHANGELOG.md", "1.4.0"): "274cb0ab4334266b47bc3f33b82c8b45f5b445aa10ae70270f4c0d0e3dd27b1f",
    ("CHANGELOG.md", "1.19.0"): "b1fe9cfef0e78438e2e715cea0ecde4b8d73815f24c9d78c233703c03d338616",
    ("CHANGELOG.md", "1.27.0"): "802990955deeb31b8a00206147033d50482914465353c70b5eec05830f6a7f4e",
    ("CHANGELOG.md", "1.28.0"): "df230879433e146fc89361aaddd2d39bd0422f8cd9b8fb50fd57691e3c56cad1",
    ("CHANGELOG.md", "1.47.0"): "1236882933c476aa79d8e4ab3884123dcf53661144fba059ebdcaeaab7a0ed1a",
    ("CHANGELOG.md", "1.48.0"): "4e8e97af9fa27d18b6ec537729a0fa98034959b9f8cf6f0f962e52acfc47d0e9",
    ("CHANGELOG.md", "1.49.0"): "dd32f9242c36c6dff23a84d07b99c4e5eb0a2f29b9ee83b224bca9b65bf85fd2",
    # Names and paths of the machines and projects around this one left out, the sense unchanged
    # (RD-1620-23); 1.4.0 above as well.
    ("CHANGELOG.md", "1.58.0"): "3427fef0b078fc2ad5a34bc6b113cd36377a5951738f8ff7e135a7779b724ca4",
    ("CHANGELOG.md", "1.59.0"): "56cdbb05734e8dc8697cd174e7b2a8238d27d21d2886a9dc84931c95be0d03ad",
}


def git(repo, *args):
    run = subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, check=False)
    return run.stdout if run.returncode == 0 else None


def sections(text, heading):
    """{version: section text, archive paths read as the paths they were}."""
    found, version, lines = {}, None, []
    for line in text.split("\n") + ["## end"]:
        if line.startswith("## "):
            if version is not None:
                found[version] = "\n".join(lines).rstrip("\n").replace(
                    JOBS + "archive/", JOBS)
            m = heading.match(line)
            version, lines = (m.group(1) if m else None), []
        if version is not None:
            lines.append(line)
    return found


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def main(argv):
    repo = argv[1] if len(argv) > 1 else "."
    tags = git(repo, "tag", "-l", "v*")
    if tags is None:
        print("no git repository here; nothing to compare")
        return 0
    tags = set(tags.split())
    findings = checked = skipped = 0
    for path, heading in FILES:
        try:
            now = sections(open(f"{repo}/{path}", encoding="utf-8").read(), heading)
        except FileNotFoundError:
            continue
        for version, text in now.items():
            if f"v{version}" not in tags:
                skipped += 1
                continue
            released = git(repo, "show", f"v{version}:{path}")
            if released is None:
                continue
            then = sections(released, heading).get(version)
            checked += 1
            if text == then or ACCEPTED.get((path, version)) == digest(text):
                continue
            findings += 1
            if then is None:
                print(f"!! {path}: the section {version} is not in the file at v{version}")
                continue
            print(f"!! {path}: the section {version} differs from its release commit v{version} "
                  "— a merge across the release put text there; move it under the coming version:")
            diff = list(difflib.unified_diff(then.split("\n"), text.split("\n"),
                                             f"v{version}:{path}", path, n=1, lineterm=""))
            print("\n".join(f"   {line}" for line in diff[:40]))
            if len(diff) > 40:
                print(f"   … {len(diff) - 40} more diff lines")
    print(f"released sections: {checked} compared with their tag, {skipped} without a tag here, "
          f"{findings} differ")
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
