#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Compares a list of files that must be the same on every channel branch.

Used by `.github/workflows/branch-drift-report.yml` (#1137 part B, decision
D-133). It reads `.github/scripts/branch-drift-files.txt`, asks git for each
file's content fingerprint on each branch, and reports every `same` file whose
fingerprint is not the same everywhere.

It only READS. It copies nothing between branches and pushes nothing.

Exit code:
  0  every `same` file matches on every branch (prints nothing but a summary)
  1  at least one file differs (the report is printed, or written to --out)
  2  it could not check (a branch could not be read, or the list is missing
     or has no `same` lines). Never read this as "no drift": the caller must
     fail loudly.

Usage:
  branch_drift_report.py --list FILE [--remote origin]
                         [--branches alpha,beta,release-candidate,main]
                         [--out FILE] [--inventory DIR_OR_PREFIX ...]
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

DEFAULT_BRANCHES = ("alpha", "beta", "release-candidate", "main")


class CouldNotCheck(Exception):
    """Raised when a result cannot be trusted; mapped to exit code 2."""


def parse_list(text: str) -> tuple[list[str], dict[str, str]]:
    """Returns (same_paths, {differs_path: reason}). Unknown lines are an error,
    so a typo such as `sane path` cannot silently drop a file from the check."""
    same: list[str] = []
    differs: dict[str, str] = {}
    for number, raw in enumerate(text.splitlines(), start=1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        body, _, reason = line.partition("#")
        parts = body.split()
        if len(parts) != 2 or parts[0] not in ("same", "differs"):
            raise CouldNotCheck(f"line {number} of the list is not `same <path>` or `differs <path>  # reason`: {raw!r}")
        kind, path = parts
        if kind == "same":
            same.append(path)
        else:
            if not reason.strip():
                raise CouldNotCheck(f"line {number}: a `differs` line needs a reason after `#`")
            differs[path] = reason.strip()
    overlap = set(same) & set(differs)
    if overlap:
        raise CouldNotCheck(f"listed as both same and differs: {sorted(overlap)}")
    return same, differs


def git(root: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True)


def blob(root: Path, remote: str, branch: str, path: str) -> str | None:
    """Fingerprint of `path` on `remote/branch`, or None if the file is not there.
    A branch that cannot be read at all is NOT 'file missing': it raises."""
    if git(root, "rev-parse", "--verify", "-q", f"{remote}/{branch}^{{commit}}").returncode != 0:
        raise CouldNotCheck(f"could not read branch {remote}/{branch} (fetch it first)")
    p = git(root, "rev-parse", "--verify", "-q", f"{remote}/{branch}:{path}")
    return p.stdout.strip() if p.returncode == 0 and p.stdout.strip() else None


def compare(root: Path, remote: str, branches: tuple[str, ...], same: list[str]) -> list[tuple[str, dict[str, str | None]]]:
    """Returns [(path, {branch: fingerprint-or-None})] for each file that is not identical everywhere."""
    drift = []
    for path in same:
        per = {b: blob(root, remote, b, path) for b in branches}
        if len(set(per.values())) != 1 or None in per.values():
            drift.append((path, per))
    return drift


def render(drift: list[tuple[str, dict[str, str | None]]], branches: tuple[str, ...], checked: int) -> str:
    out = [
        "These files are meant to be the same on every channel branch, but are not:",
        "",
    ]
    for path, per in drift:
        majority = {}
        for v in per.values():
            majority[v] = majority.get(v, 0) + 1
        common = max(majority, key=lambda k: majority[k])
        odd = [b for b in branches if per[b] != common]
        out.append(f"- `{path}`")
        for b in branches:
            state = "missing" if per[b] is None else f"`{per[b][:10]}`"
            note = "  **differs**" if b in odd and len(odd) < len(branches) else ""
            out.append(f"  - {b}: {state}{note}")
    out += [
        "",
        f"Checked {checked} file(s) on {', '.join(branches)}.",
        "",
        "**What to do:** work out which copy is right, then bring the others into line by a normal pull request "
        "(nothing here copies or pushes anything). If a difference is deliberate, change its line in "
        "`.github/scripts/branch-drift-files.txt` from `same` to `differs  # reason`.",
        "",
        "**To switch this report off entirely:** set the repository variable `DRIFT_REPORT_ENABLED` to `false` "
        "(Settings > Secrets and variables > Actions > Variables). Delete the variable, or set it to anything "
        "else, to switch it back on.",
        "",
        "Opened and updated automatically by `.github/workflows/branch-drift-report.yml`; it closes itself once "
        "everything matches again.",
    ]
    return "\n".join(out)


def inventory(root: Path, remote: str, branches: tuple[str, ...], prefixes: list[str]) -> str:
    """A measuring aid: for every file under the given prefixes on any branch, which branches have it and how many versions exist."""
    names: set[str] = set()
    for b in branches:
        p = git(root, "ls-tree", "-r", "--name-only", f"{remote}/{b}", "--", *prefixes)
        if p.returncode != 0:
            raise CouldNotCheck(f"could not list {remote}/{b}: {p.stderr.strip()}")
        names.update(p.stdout.split())
    rows = ["| file | on | versions |", "|---|---|---|"]
    for name in sorted(names):
        per = {b: blob(root, remote, b, name) for b in branches}
        have = [b for b in branches if per[b]]
        versions = len({v for v in per.values() if v})
        rows.append(f"| `{name}` | {', '.join(have)} | {versions} |")
    return "\n".join(rows)


def _run() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--list", required=True, type=Path)
    ap.add_argument("--root", type=Path, default=Path("."))
    ap.add_argument("--remote", default="origin")
    ap.add_argument("--branches", default=",".join(DEFAULT_BRANCHES))
    ap.add_argument("--out", type=Path)
    ap.add_argument("--inventory", nargs="*")
    args = ap.parse_args()
    branches = tuple(b for b in args.branches.split(",") if b)
    try:
        if args.inventory is not None:
            print(inventory(args.root, args.remote, branches, args.inventory or [".github"]))
            return 0
        if not args.list.is_file():
            raise CouldNotCheck(f"the list {args.list} does not exist")
        same, _ = parse_list(args.list.read_text(encoding="utf-8"))
        if not same:
            raise CouldNotCheck("the list has no `same` lines, so there is nothing to check")
        drift = compare(args.root, args.remote, branches, same)
    except CouldNotCheck as error:
        print(f"::error::Branch drift report could not run: {error}", file=sys.stderr)
        return 2
    if not drift:
        print(f"All {len(same)} listed file(s) are identical on {', '.join(branches)}.")
        return 0
    text = render(drift, branches, len(same))
    if args.out:
        args.out.write_text(text + "\n", encoding="utf-8")
    print(text)
    return 1


def main() -> int:
    """Any unexpected failure is "could not check" (2), never "drift" (1)."""
    try:
        return _run()
    except SystemExit:
        raise
    except Exception as error:  # noqa: BLE001 - deliberately broad
        print(f"::error::Branch drift report could not run: unexpected {type(error).__name__}: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
