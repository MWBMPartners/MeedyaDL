#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Self-test for `check_gamdl_locks.py`: copies the real lists into a fake
repository, breaks one thing at a time and runs the real check against it.
The untouched copy must be clean.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_ROOT = _HERE.parents[1]
_CHECK = _HERE / "check_gamdl_locks.py"
_FILES = (
    "src-tauri/tool-versions.toml",
    "src-tauri/src/services/gamdl_capabilities.rs",
)


def run(break_it=None):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for name in _FILES:
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(_ROOT / name, root / name)
        shutil.copytree(_ROOT / "src-tauri/gamdl-locks", root / "src-tauri/gamdl-locks")
        if break_it:
            break_it(root / "src-tauri/gamdl-locks")
        done = subprocess.run(
            [sys.executable, str(_CHECK), "--strict", "--root", str(root)],
            capture_output=True,
            text=True,
        )
        return done.returncode, done.stdout


def edit(name, old, new):
    def change(locks):
        path = locks / name
        text = path.read_text(encoding="utf-8")
        assert old in text, (name, old)
        path.write_text(text.replace(old, new, 1), encoding="utf-8")

    return change


def append(name, extra):
    def change(locks):
        with (locks / name).open("a", encoding="utf-8") as handle:
            handle.write(extra)

    return change


def main() -> int:
    failures = []
    code, out = run()
    if code != 0:
        failures.append(f"the real lists should be clean:\n{out}")
    cases = {
        "a missing list file": (lambda d: (d / "gamdl-3.9.1.txt").unlink(), "has no list file"),
        "a list not in the index": (
            lambda d: (d / "gamdl-9.9.9.txt").write_text("a==1 \\\n    --hash=sha256:" + "0" * 64),
            "not in the index",
        ),
        "a recommended version without a list": (
            edit("index.toml", 'version = "3.9.1"', 'version = "3.9.2"'),
            "the recommended version) has no list",
        ),
        "an option in a list": (
            append("gamdl-3.9.1.txt", "--index-url https://example.com\n"),
            "not a pinned package",
        ),
        "a range instead of a pin": (
            append("gamdl-3.9.1.txt", "left-pad>=1.0\n"),
            "not a pinned package",
        ),
        "a package without a fingerprint": (
            append("gamdl-3.9.1.txt", "left-pad==1.0\n"),
            "without a fingerprint",
        ),
        "a refused release with a list": (
            edit("index.toml", 'version = "4.0.2"', 'version = "4.0.1"'),
            "is refused but has a list",
        ),
        "a changed shipped wheel": (
            lambda d: (d / "wheels/construct-2.8.8-py3-none-any.whl").write_bytes(b"other"),
            "does not match its fingerprint",
        ),
    }
    def uncover(locks):
        path = locks / "index.toml"
        text = path.read_text(encoding="utf-8")
        head, _, tail = text.partition('version = "3.9.1"')
        tail = tail.replace('macos = ["3.10", "3.11", "3.12", ', 'macos = ["3.10", "3.11", ', 1)
        path.write_text(head + 'version = "3.9.1"' + tail, encoding="utf-8")

    cases["an uncovered portable Python"] = (uncover, "does not cover macos")

    for label, (break_it, expected) in cases.items():
        code, out = run(break_it)
        if code != 1 or expected not in out or "###" not in out:
            failures.append(f"{label}: expected '{expected}', got {code}:\n{out}")

    for failure in failures:
        print(f"FAIL: {failure}")
    print(f"{len(cases) + 1 - len(failures)} of {len(cases) + 1} passed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
