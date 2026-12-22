#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Self-test for `branch_drift_report.py`. Builds a throw-away git repository
with four fake remote branches and proves: identical files are quiet (exit 0),
a changed file and a missing file are reported (exit 1), an unreadable branch
and a bad list are exit 2 (never "no drift"), and `differs` lines are never
reported. Run: `python3 .github/scripts/test_branch_drift_report.py`
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "branch_drift_report.py"
BRANCHES = ("alpha", "beta", "release-candidate", "main")


def git(root: Path, *a: str) -> str:
    p = subprocess.run(["git", "-C", str(root), *a], capture_output=True, text=True, check=True)
    return p.stdout.strip()


def make_repo(files_by_branch: dict[str, dict[str, str]]) -> Path:
    tmp = Path(tempfile.mkdtemp())
    git(tmp, "init", "-q")
    git(tmp, "config", "user.email", "t@example.invalid")
    git(tmp, "config", "user.name", "t")
    for branch, files in files_by_branch.items():
        git(tmp, "checkout", "-q", "--orphan", f"w-{branch}")
        git(tmp, "rm", "-rfq", "--ignore-unmatch", ".")
        for name, text in files.items():
            (tmp / name).parent.mkdir(parents=True, exist_ok=True)
            (tmp / name).write_text(text)
            git(tmp, "add", name)
        git(tmp, "commit", "-q", "--allow-empty", "-m", branch)
        git(tmp, "update-ref", f"refs/remotes/origin/{branch}", "HEAD")
    return tmp


def run(root: Path, listing: str, branches: str = ",".join(BRANCHES)) -> tuple[int, str]:
    lst = root / "list.txt"
    lst.write_text(listing)
    p = subprocess.run(
        [sys.executable, "-I", str(SCRIPT), "--list", str(lst), "--root", str(root), "--branches", branches],
        capture_output=True,
        text=True,
    )
    return p.returncode, p.stdout + p.stderr


def main() -> int:
    failures: list[str] = []

    def expect(label: str, cond: bool, out: str = "") -> None:
        if not cond:
            failures.append(f"{label}\n{out}")

    # An unexpected failure (an unreadable list file) is "could not check" (2),
    # never "drift" (1).
    bad_root = make_repo({b: {"a.yml": "one\n"} for b in BRANCHES})
    bad_list = bad_root / "bad.txt"
    bad_list.write_bytes(b"same \xff\xfe.yml\n")
    p = subprocess.run(
        [sys.executable, "-I", str(SCRIPT), "--list", str(bad_list), "--root", str(bad_root)],
        capture_output=True,
        text=True,
    )
    expect("an unexpected error exits 2", p.returncode == 2, p.stdout + p.stderr)

    same_all = {b: {"a.yml": "one\n", "b.yml": "two\n"} for b in BRANCHES}
    root = make_repo(same_all)
    rc, out = run(root, "same a.yml\nsame b.yml\n")
    expect("identical files are quiet", rc == 0 and "identical" in out, out)

    changed = {b: dict(f) for b, f in same_all.items()}
    changed["beta"]["a.yml"] = "ONE\n"
    root = make_repo(changed)
    rc, out = run(root, "same a.yml\nsame b.yml\n")
    expect("a changed file is reported", rc == 1 and "`a.yml`" in out and "beta" in out and "**differs**" in out, out)
    expect("an unchanged file is not reported", "`b.yml`" not in out, out)
    rc, out = run(root, "same b.yml\ndiffers a.yml  # deliberate\n")
    expect("a `differs` file is never reported", rc == 0, out)
    rc, out = run(root, "# a.yml is not listed\nsame b.yml\n")
    expect("an unlisted file is ignored", rc == 0, out)

    missing = {b: dict(f) for b, f in same_all.items()}
    del missing["main"]["b.yml"]
    root = make_repo(missing)
    rc, out = run(root, "same b.yml\n")
    expect("a missing file is reported", rc == 1 and "missing" in out, out)

    rc, out = run(root, "same b.yml\n", branches="alpha,nonexistent")
    expect("an unreadable branch is exit 2, not 'no drift'", rc == 2 and "could not read branch" in out, out)
    rc, out = run(root, "sane b.yml\n")
    expect("a mistyped list line is exit 2", rc == 2, out)
    rc, out = run(root, "# nothing\n")
    expect("a list with no `same` lines is exit 2", rc == 2, out)
    rc, out = run(root, "differs b.yml\n")
    expect("a `differs` line with no reason is exit 2", rc == 2, out)

    # the real list parses and names real files
    from importlib.util import module_from_spec, spec_from_file_location

    spec = spec_from_file_location("brd", SCRIPT)
    mod = module_from_spec(spec)
    spec.loader.exec_module(mod)
    same, differs = mod.parse_list((HERE / "branch-drift-files.txt").read_text())
    expect("the real list has `same` lines", len(same) >= 1, str(same))
    for path in same:
        expect(f"{path} exists in this checkout", (HERE.parents[1] / path).exists(), path)

    if failures:
        print("FAILED:")
        for f in failures:
            print(" -", f)
        return 1
    print("branch_drift_report self-test: all cases passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
