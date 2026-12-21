#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Finds places where a workflow reads GitHub's command-line tool (`gh ... --json`)
and would treat a MISSING field the same as an ordinary "no" answer.

WHY THIS EXISTS (#1137 part A)
------------------------------
The list of fields `gh` can return is not promised to stay the same. In
September 2026 one field (`merged`) vanished. The security forward-port
step read it, saw nothing, took that as "not merged, nothing to do", and
went green. For three weeks every security fix stayed on `main` and
nothing said so (#1135).

The dangerous shape is not a crash. It is a field that goes missing and
is then read as "false" or "empty", so the run ends green having done
nothing. This check looks for the five shapes that do that:

  1. SWALLOWED  a `gh ... --json` command whose error is thrown away
                (`2>/dev/null`, `|| true`, `|| continue`, `|| :`);
  2. DEFAULTED  a `--jq` / `-q` answer given a stand-in value
                (`// false`, `// ""`, `// 0`, `// null`) so a missing field
                reads as an answer. (`.[0].x // empty` on a list is fine:
                an empty list is a real "none".);
  3. COMPARED   `VAR=$(gh ... --json F --jq .F)` followed by a test on
                `"$VAR"` with no test that VAR is non-empty, so a missing
                field reads as "not equal";
  4. UNGUARDED  `VAR=$(gh ... --json ...)` followed by `jq ... <<<"$VAR"`
                reads with no presence test (`has(...)`, `jq -e`) anywhere
                in the same step;
  5. PYTHON     a Python `subprocess.run([... "--json" ...])` whose result
                is never looked at (`check=True` or `.returncode`).

A line can be accepted on purpose by writing `# gh-json-ok: <reason>` on the
same line or the line above. The reason must say how a missing field is
noticed instead. An empty reason does not count.

WHAT IT DOES NOT COVER
----------------------
It reads text, not meaning. It cannot tell whether a presence test it finds
really covers every field read afterwards; it only insists a test exists.
It does not ask `gh` which fields exist (that needs network and a pinned
`gh`), and it does not look at `gh api` calls, whose answers are plain
GitHub JSON rather than `gh`'s own changeable field list.

Standard library only. Findings are `  • path:line — message` under a `###`
heading (the pull-request workflow drops findings without one).

Usage: check_gh_json_fields.py [--strict] [--root DIR]
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

SCAN_GLOBS = (
    ".github/workflows/*.yml",
    ".github/scripts/*.sh",
    ".github/scripts/*.py",
)

OK_MARK = re.compile(r"#\s*gh-json-ok:\s*\S")
STEP_START = re.compile(r"^\s*-\s*name:")
GH_JSON = re.compile(r"\bgh\b[^\n]*?--json\b")
SWALLOW = re.compile(r"2>\s*/dev/null|\|\|\s*(true|continue|:|echo\b)")
DEFAULTED = re.compile(r"//\s*(false|null|0|\"[^\"]*\"|'[^']*')")
ASSIGN = re.compile(r"^\s*(?:local\s+)?([A-Za-z_][A-Za-z0-9_]*)=\$\(\s*gh\b")
GUARD = re.compile(r"has\(|jq\s+-e|jq\s+--exit-status|\bjq\s+-[a-zA-Z]*e\b")


def logical_lines(lines: list[str]) -> list[tuple[int, int, str]]:
    """Joins shell backslash continuations. Returns (first_line, last_line, text)."""
    out = []
    i = 0
    while i < len(lines):
        start = i
        text = lines[i]
        while text.rstrip().endswith("\\") and i + 1 < len(lines):
            i += 1
            text = text.rstrip()[:-1] + " " + lines[i].strip()
        out.append((start + 1, i + 1, text))
        i += 1
    return out


def marked(lines: list[str], first: int, last: int) -> bool:
    """True if a `# gh-json-ok: reason` is on the command's lines or just above."""
    lo = max(first - 2, 0)
    return any(OK_MARK.search(lines[n]) for n in range(lo, last))


def step_bounds(lines: list[str], at: int) -> tuple[int, int]:
    """0-based [start, end) of the workflow step (or whole file) around line `at`."""
    start = 0
    for n in range(at, -1, -1):
        if STEP_START.match(lines[n]):
            start = n
            break
    end = len(lines)
    for n in range(at + 1, len(lines)):
        if STEP_START.match(lines[n]):
            end = n
            break
    return start, end


def check_file(path: Path, shown: str) -> list[str]:
    findings: list[str] = []
    text = path.read_text(encoding="utf-8", errors="replace")
    lines = text.splitlines()
    is_py = path.suffix == ".py"

    for first, last, joined in logical_lines(lines):
        stripped = joined.lstrip()
        if stripped.startswith("#"):
            continue
        if GH_JSON.search(joined) and not is_py:
            if marked(lines, first, last):
                continue
            if SWALLOW.search(joined):
                findings.append(
                    f"{shown}:{first} — the error from this `gh --json` command is thrown away, "
                    "so a field that has gone missing looks like a normal empty result"
                )
            if DEFAULTED.search(joined):
                findings.append(
                    f"{shown}:{first} — this `gh --json` answer is given a stand-in value "
                    "(`// false` or similar), so a missing field reads as an answer"
                )
            m = ASSIGN.match(joined)
            if m:
                var = m.group(1)
                s, e = step_bounds(lines, first - 1)
                body = "\n".join(lines[s:e])
                after = "\n".join(lines[last:e])
                presence_test = bool(GUARD.search(body))
                nonempty_test = bool(
                    re.search(rf'\[\[?\s+-[nz]\s+"?\${{?{var}\b', body)
                    or re.search(rf'\bcase\s+"?\${{?{var}\b', body)
                )
                # 3: compared directly
                if re.search(rf'"\${{?{var}}}?"\s*(!=|==|=)\s', after) and not (presence_test or nonempty_test):
                    findings.append(
                        f"{shown}:{first} — `{var}` comes from `gh --json` and is compared "
                        "without first checking it is not empty, so a missing field reads as "
                        '"not equal"'
                    )
                # 4: read through jq with no presence test
                elif re.search(rf'jq\b[^\n]*<<<\s*"\${{?{var}}}?"', after) and not presence_test:
                    findings.append(
                        f"{shown}:{first} — fields of `{var}` (from `gh --json`) are read with "
                        "`jq` and nothing in this step tests that they exist (`has(...)` or `jq -e`)"
                    )
    if is_py:
        for n, line in enumerate(lines):
            if '"--json"' in line or "'--json'" in line:
                # the call starts at the nearest `subprocess.run(` above
                start = n
                while start > 0 and "subprocess.run(" not in lines[start]:
                    start -= 1
                end = n
                while end < len(lines) - 1 and "capture_output" not in lines[end] and ")" not in "".join(lines[end + 1:end + 2]):
                    end += 1
                if marked(lines, start + 1, n + 1):
                    continue
                window = "\n".join(lines[start : min(end + 15, len(lines))])
                if "check=True" not in window and ".returncode" not in window:
                    findings.append(
                        f"{shown}:{n + 1} — the result of this `gh --json` call is never checked "
                        "(`check=True` or `.returncode`)"
                    )
    # Workflows embed Python in `run:` blocks, so look for the same shape there.
    if not is_py and path.suffix == ".yml":
        for n, line in enumerate(lines):
            if '"--json"' in line:
                start = n
                while start > 0 and "subprocess.run(" not in lines[start]:
                    start -= 1
                if marked(lines, start + 1, n + 1):
                    continue
                window = "\n".join(lines[start : min(n + 25, len(lines))])
                if "check=True" not in window and ".returncode" not in window:
                    findings.append(
                        f"{shown}:{n + 1} — the result of this `gh --json` call is never checked "
                        "(`check=True` or `.returncode`)"
                    )
    return findings


def check(root: Path) -> list[str]:
    findings: list[str] = []
    files: list[Path] = []
    for pattern in SCAN_GLOBS:
        files.extend(sorted(root.glob(pattern)))
    if not any(p.parent.name == "workflows" for p in files):
        return [".github/workflows:1 — no workflow files found; this check has nothing to read"]
    for path in files:
        findings.extend(check_file(path, path.relative_to(root).as_posix()))
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description="Find gh --json readers that hide a missing field.")
    parser.add_argument("--strict", action="store_true")
    parser.add_argument("--root", default=Path(__file__).resolve().parents[2], type=Path)
    args = parser.parse_args()
    findings = check(args.root)
    if not findings:
        print("gh --json readers: none treat a missing field as an ordinary answer.")
        return 0
    print("### `gh --json` readers that could hide a missing field")
    for finding in findings:
        print(f"  • {finding}")
    return 1 if args.strict else 0


if __name__ == "__main__":
    sys.exit(main())
