#!/usr/bin/env python3
"""The list scripts/ci-flaky.sh prints (RD-1580-15).

    ci-flaky.py <since> <runs> <unread>   < warnings

Standard input holds one flaky warning per line, `<day> <run> <message>`, the message as
scripts/lib/junit-flaky.py wrote it: `<test> failed <n>x and passed on retry, on <platform>,
run <id> attempt <n>[ — first failure: …]`. Printed is one line per test, the most frequent
first: its count, its platforms, its first and its last day. A line that is no such warning is
counted and named, never dropped silently. Always exits 0.
"""

import re
import sys

WARNING = re.compile(r"^(\S+) (\d+) (.+?) failed \d+x and passed on retry, on ([A-Za-z]+),")


def main(since, runs, unread):
    tests = {}
    strange = 0
    total = 0
    for line in sys.stdin:
        line = line.rstrip("\n")
        if not line:
            continue
        match = WARNING.match(line)
        if not match:
            strange += 1
            continue
        day, _run, test, platform = match.groups()
        total += 1
        entry = tests.setdefault(test, {"count": 0, "platforms": set(), "days": []})
        entry["count"] += 1
        entry["platforms"].add(platform)
        entry["days"].append(day)

    print(f"==> flaky tests of the public CI since {since}: "
          f"{total} warning(s) on {len(tests)} test(s) in {runs} run(s)")
    for test, entry in sorted(tests.items(), key=lambda item: (-item[1]["count"], item[0])):
        days = sorted(entry["days"])
        print(f"    {entry['count']:>3}x  {test}  "
              f"[{', '.join(sorted(entry['platforms']))}]  {days[0]} to {days[-1]}")
    if strange:
        print(f"    {strange} warning(s) titled flaky in another form, not counted above")
    if int(unread):
        print(f"    {unread} run(s) or job(s) GitHub did not answer for: the list is short of them")
    if tests:
        print("    a report, no gate: each of them is worth a job before it is red on a release")
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:4]))
