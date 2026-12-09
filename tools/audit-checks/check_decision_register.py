#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Shape check for the decision register in `docs/decisions/`.

It reports; it never edits. A record is never edited once written, so this
checks the SHAPE only. Whether a decision is still true needs a person.

What it checks:

1. File names are `D-NNN-slug.md` (three digits, lower-case slug), and no
   number is used twice.
2. Each record starts with `# D-NNN — title` and the number matches its file
   name, and has the fields Date (YYYY-MM-DD), Question, Answer, Rules out,
   Implemented in, Issue and Supersedes.
3. The index (`docs/decisions/README.md`) has exactly one well-formed row for
   every record, linking to the right file, with a date and a status.
4. Supersessions point both ways. A `Supersedes:` line naming D-NNN means the
   earlier record must exist, and the later one must be reachable from the
   earlier: either the earlier record names it, or the index row for the
   earlier record names it (its status, e.g. "Superseded by D-103"), or the
   index's "Forward links" section lists it. Because records are never
   edited, the index is where those forward links live (#1523). A
   `Supersedes:` line that starts with "nothing", "no earlier record",
   "no record" or "no decision record" names none: the record numbers that
   follow in such a sentence are context, not replacements.

Output: findings as `  • path:line — message` bullets under a `### `
heading. Exit 0, or 1 under --strict when anything is found. A missing
register is itself a finding, so "could not check" never reads as "clean".

Usage:
  python3 tools/audit-checks/check_decision_register.py [--strict] [--root <dir>]
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

FILE_RE = re.compile(r"^D-(\d{3})-[a-z0-9][a-z0-9-]*\.md$")
TITLE_RE = re.compile(r"^# D-(\d{3}) — \S")
FIELDS = ("Date", "Question", "Answer", "Rules out", "Implemented in", "Issue", "Supersedes")
ROW_RE = re.compile(
    r"^\| \[D-(\d{3})\]\(([^)]*)\) \| (\d{4}-\d{2}-\d{2}) \| (.+?) \| (.+?) \|$"
)
NONE_START = re.compile(r"^(nothing|no earlier record|no record|no decision record)\b", re.I)
REF_RE = re.compile(r"D-(\d{3})")


def check(root: Path) -> list[str]:
    rel = "docs/decisions"
    folder = root / rel
    findings: list[str] = []
    if not folder.is_dir():
        return [f"  • {rel}:0 — the decision register folder is missing; nothing was checked"]
    readme = folder / "README.md"
    if not readme.is_file():
        return [f"  • {rel}/README.md:0 — the register index is missing; nothing was checked"]

    records: dict[str, tuple[str, list[str]]] = {}  # number -> (file name, lines)
    for path in sorted(folder.iterdir()):
        if path.name == "README.md" or not path.is_file():
            continue
        m = FILE_RE.match(path.name)
        if not m:
            findings.append(f"  • {rel}/{path.name}:0 — file name is not `D-NNN-slug.md`")
            continue
        num = m.group(1)
        if num in records:
            findings.append(
                f"  • {rel}/{path.name}:0 — number D-{num} is already used by {records[num][0]}"
            )
            continue
        try:
            lines = path.read_text(encoding="utf-8").splitlines()
        except OSError as err:
            findings.append(f"  • {rel}/{path.name}:0 — could not be read ({err})")
            continue
        records[num] = (path.name, lines)

    supersedes: dict[str, list[tuple[str, int]]] = {}  # later -> [(earlier, line)]
    for num, (name, lines) in records.items():
        where = f"{rel}/{name}"
        tm = TITLE_RE.match(lines[0]) if lines else None
        if not tm:
            findings.append(f"  • {where}:1 — first line is not `# D-NNN — title`")
        elif tm.group(1) != num:
            findings.append(f"  • {where}:1 — title says D-{tm.group(1)} but the file is D-{num}")
        for field in FIELDS:
            hits = [i for i, l in enumerate(lines) if l.startswith(f"- **{field}:**")]
            if not hits:
                findings.append(f"  • {where}:0 — missing the `{field}` field")
                continue
            value = lines[hits[0]].split(":**", 1)[1].strip()
            if field == "Date" and not re.fullmatch(r"\d{4}-\d{2}-\d{2}", value):
                findings.append(f"  • {where}:{hits[0] + 1} — Date is not YYYY-MM-DD")
            if field == "Supersedes":
                for i in hits:
                    text = lines[i].split(":**", 1)[1].strip()
                    if NONE_START.match(text):
                        continue
                    for ref in sorted(set(REF_RE.findall(text))):
                        supersedes.setdefault(num, []).append((ref, i + 1))

    # Index rows.
    index_lines = readme.read_text(encoding="utf-8").splitlines()
    rows: dict[str, tuple[int, str]] = {}  # number -> (line, row text)
    in_forward = False
    forward: list[tuple[int, str]] = []
    for i, line in enumerate(index_lines, start=1):
        if line.startswith("## "):
            in_forward = line.lower().startswith("## forward links")
            continue
        if in_forward:
            forward.append((i, line))
        if not line.startswith("| [D-"):
            continue
        m = ROW_RE.match(line)
        if not m:
            findings.append(f"  • {rel}/README.md:{i} — index row is not well formed")
            continue
        num, target = m.group(1), m.group(2)
        if num in rows:
            findings.append(f"  • {rel}/README.md:{i} — D-{num} has two index rows")
            continue
        rows[num] = (i, line)
        if num in records and target != records[num][0]:
            findings.append(
                f"  • {rel}/README.md:{i} — row D-{num} links to {target}, the file is {records[num][0]}"
            )
    for num, (name, _) in records.items():
        if num not in rows:
            findings.append(f"  • {rel}/README.md:0 — no index row for D-{num} ({name})")
    for num, (i, _) in rows.items():
        if num not in records:
            findings.append(f"  • {rel}/README.md:{i} — index row D-{num} has no record file")

    # Supersessions point both ways.
    for later, items in sorted(supersedes.items()):
        for earlier, line_no in items:
            where = f"{rel}/{records[later][0]}:{line_no}"
            if earlier not in records:
                findings.append(f"  • {where} — supersedes D-{earlier}, which does not exist")
                continue
            if earlier == later:
                findings.append(f"  • {where} — D-{later} supersedes itself")
                continue
            token = f"D-{later}"
            in_record = any(token in l for l in records[earlier][1])
            in_row = earlier in rows and token in rows[earlier][1]
            in_forward_list = any(
                token in text and f"D-{earlier}" in text for _, text in forward
            )
            if not (in_record or in_row or in_forward_list):
                findings.append(
                    f"  • {where} — supersedes D-{earlier}, but D-{earlier} and the index "
                    f"say nothing about {token} (add a forward link to the index; "
                    "never edit the record)"
                )
    return findings


def main(argv: list[str]) -> int:
    strict = "--strict" in argv
    root = Path(__file__).resolve().parents[2]
    if "--root" in argv:
        root = Path(argv[argv.index("--root") + 1])
    findings = check(root)
    print("### Decision register shape (check_decision_register.py)")
    if findings:
        print("\n".join(findings))
        print(f"\n{len(findings)} finding(s).")
        return 1 if strict else 0
    print("OK -- every record and index row is well formed; supersessions point both ways.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
