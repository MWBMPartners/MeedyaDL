#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Self-test for `check_decision_register.py`.

Builds small fake registers and runs the real check against them as a
subprocess, asserting the printed output (the `### ` heading included, since
the workflow discards bullets without it). Also runs it against the real
repository, which must be clean.

Run directly: `python3 tools/audit-checks/test_check_decision_register.py`
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_CHECK = _HERE / "check_decision_register.py"


def record(num, supersedes="nothing.", date="2026-12-01", title=None):
    return (
        f"# D-{num} — {title or 'A title'}\n\n"
        f"- **Date:** {date}\n- **Question:** Q?\n- **Answer:** A.\n"
        "- **Rules out:** x\n- **Implemented in:** y\n- **Issue:** #1\n"
        f"- **Supersedes:** {supersedes}\n"
    )


def row(num, name, status="In force"):
    return f"| [D-{num}]({name}) | 2026-12-01 | Q | {status} |\n"


HEAD = "# Decisions\n\n## The register\n\n| No. | Date | Decision | Status |\n|---|---|---|---|\n"


def run(files, index_rows, extra="", strict=True):
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp) / "docs" / "decisions"
        folder.mkdir(parents=True)
        for name, text in files.items():
            (folder / name).write_text(text, encoding="utf-8")
        (folder / "README.md").write_text(HEAD + index_rows + extra, encoding="utf-8")
        args = [sys.executable, str(_CHECK), "--root", tmp] + (["--strict"] if strict else [])
        p = subprocess.run(args, capture_output=True, text=True)
        return p.returncode, p.stdout + p.stderr


def main() -> int:
    failures: list[str] = []

    def expect(label, cond):
        if not cond:
            failures.append(label)

    a, b = "D-001-first.md", "D-002-second.md"
    rows = row("001", a) + row("002", b)

    code, out = run({a: record("001"), b: record("002")}, rows)
    expect("clean register: exit 0, no bullets", code == 0 and "•" not in out)

    code, out = run({a: record("001"), "d-2-bad.md": record("002")}, row("001", a))
    expect("bad file name is caught", code == 1 and "d-2-bad.md" in out and "###" in out)

    code, out = run({a: record("001").replace("# D-001", "# D-009"), b: record("002")}, rows)
    expect("title number mismatch is caught", code == 1 and "title says D-009" in out)

    code, out = run({a: record("001").replace("- **Answer:** A.\n", ""), b: record("002")}, rows)
    expect("missing field is caught", code == 1 and "`Answer`" in out)

    code, out = run({a: record("001", date="1 Dec"), b: record("002")}, rows)
    expect("bad date is caught", code == 1 and "YYYY-MM-DD" in out)

    code, out = run({a: record("001"), b: record("002")}, row("001", a))
    expect("missing index row is caught", code == 1 and "no index row for D-002" in out)

    code, out = run({a: record("001")}, rows)
    expect("index row without a record is caught", code == 1 and "has no record file" in out)

    code, out = run({a: record("001"), b: record("002")}, row("001", a) + row("002", "D-002-x.md"))
    expect("wrong link target is caught", code == 1 and "links to D-002-x.md" in out)

    code, out = run({a: record("001"), b: record("002")}, rows + "| [D-002](D-002-second.md) broken\n")
    expect("malformed row is caught", code == 1 and "not well formed" in out)

    code, out = run({a: record("001"), b: record("002")}, rows + row("002", b))
    expect("duplicate index row is caught", code == 1 and "two index rows" in out)

    # Supersession with no way back from the earlier record.
    code, out = run({a: record("001"), b: record("002", "D-001.")}, rows)
    expect("missing back-link is caught", code == 1 and "supersedes D-001" in out)

    # Back-link kept in the index status.
    code, out = run(
        {a: record("001"), b: record("002", "D-001.")},
        row("001", a, "Superseded by D-002") + row("002", b),
    )
    expect("back-link in the index status passes", code == 0)

    # Back-link kept in a forward-links section.
    code, out = run(
        {a: record("001"), b: record("002", "D-001, only in point 2.")},
        rows,
        extra="\n## Forward links\n\n- D-001 is replaced by D-002 (point 2).\n",
    )
    expect("back-link in the forward-links section passes", code == 0)

    # Back-link written in the earlier record itself.
    code, out = run(
        {a: record("001") + "Replaced by D-002.\n", b: record("002", "D-001.")}, rows
    )
    expect("back-link inside the earlier record passes", code == 0)

    # "nothing ... D-001" is context, not a replacement.
    code, out = run({a: record("001"), b: record("002", "nothing. D-001 still applies.")}, rows)
    expect("'nothing' sentence names no replacement", code == 0)

    code, out = run({a: record("001"), b: record("002", "D-007.")}, rows)
    expect("superseding a missing record is caught", code == 1 and "does not exist" in out)

    code, out = run({a: record("001"), b: record("002")}, rows, strict=False)
    expect("clean without --strict exits 0", code == 0)
    code, out = run({a: record("001", date="x"), b: record("002")}, rows, strict=False)
    expect("finding without --strict exits 0", code == 0 and "•" in out)

    # Missing register is itself a finding.
    with tempfile.TemporaryDirectory() as tmp:
        p = subprocess.run([sys.executable, str(_CHECK), "--root", tmp, "--strict"],
                           capture_output=True, text=True)
        expect("missing register is a finding", p.returncode == 1 and "•" in p.stdout)

    real = subprocess.run([sys.executable, str(_CHECK), "--strict"], capture_output=True, text=True)
    expect("real repository is clean", real.returncode == 0 and "•" not in real.stdout)

    if failures:
        print("FAILED:")
        for f in failures:
            print(f"  - {f}")
        return 1
    print("OK -- all decision register check cases behave")
    return 0


if __name__ == "__main__":
    sys.exit(main())
