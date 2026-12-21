#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Self-test for `check_gh_json_fields.py`.

Builds small fake workflow folders and runs the real check on them as a
subprocess. It proves three things: the real repository is clean, each rule
catches a planted fault (a check nobody has seen fail proves nothing), and the
`# gh-json-ok:` marker and a real presence test are accepted. It also checks
the `### ` heading is printed, because the pull-request workflow drops
findings that have none.

Run directly: `python3 tools/audit-checks/test_check_gh_json_fields.py`
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_CHECK = _HERE / "check_gh_json_fields.py"
_REPO = _HERE.parents[1]


def step(run: str) -> str:
    body = "\n".join("          " + line for line in run.strip("\n").splitlines())
    return f"jobs:\n  j:\n    steps:\n      - name: s\n        run: |\n{body}\n"


def run_on(text: str, name: str = "w.yml") -> tuple[int, str]:
    with tempfile.TemporaryDirectory() as tmp:
        wf = Path(tmp) / ".github" / "workflows"
        wf.mkdir(parents=True)
        (wf / name).write_text(text, encoding="utf-8")
        p = subprocess.run(
            [sys.executable, "-I", str(_CHECK), "--strict", "--root", tmp],
            capture_output=True,
            text=True,
        )
        return p.returncode, p.stdout + p.stderr


def main() -> int:
    failures: list[str] = []

    def expect(label: str, cond: bool, out: str = "") -> None:
        if not cond:
            failures.append(f"{label}\n{out}")

    # The real repository must be clean.
    p = subprocess.run(
        [sys.executable, "-I", str(_CHECK), "--strict", "--root", str(_REPO)],
        capture_output=True,
        text=True,
    )
    expect("real repository is clean", p.returncode == 0, p.stdout + p.stderr)

    # 1 swallowed
    rc, out = run_on(step('X=$(gh pr view 1 --json state 2>/dev/null) || true\n'))
    expect("swallowed error is reported", rc == 1 and "thrown away" in out and "###" in out and "•" in out, out)
    rc, out = run_on(step("gh pr list --json number \\\n  --jq '.[0].number' || continue\n"))
    expect("swallowed error across a continued line is reported", rc == 1 and "thrown away" in out, out)

    # 2 defaulted
    rc, out = run_on(step("M=$(gh pr view 1 --json merged --jq '.merged // false')\n"))
    expect("a stand-in value is reported", rc == 1 and "stand-in" in out, out)
    rc, out = run_on(step("N=$(gh issue list --json number --jq '.[0].number // empty')\necho \"$N\"\n"))
    expect("`.[0].x // empty` on a list is accepted", rc == 0, out)

    # 3 compared
    rc, out = run_on(step('D=$(gh release view t --json isDraft --jq .isDraft)\nif [ "$D" != "true" ]; then echo x; fi\n'))
    expect("an unchecked comparison is reported", rc == 1 and "compared" in out, out)
    rc, out = run_on(step('D=$(gh release view t --json isDraft --jq .isDraft)\ncase "$D" in true|false) ;; *) exit 1;; esac\nif [ "$D" != "true" ]; then echo x; fi\n'))
    expect("a case test on the value is accepted", rc == 0, out)
    rc, out = run_on(step('D=$(gh release view t --json isDraft --jq .isDraft)\n[ -n "$D" ] || exit 1\nif [ "$D" != "true" ]; then echo x; fi\n'))
    expect("a non-empty test on the value is accepted", rc == 0, out)

    # 4 unguarded jq reads
    rc, out = run_on(step("J=$(gh pr view 1 --json number,state)\nS=$(jq -r .state <<<\"$J\")\n"))
    expect("unguarded jq reads are reported", rc == 1 and "nothing in this step tests" in out, out)
    rc, out = run_on(step("J=$(gh pr view 1 --json number,state)\n[ -z \"$J\" ] && exit 0\nS=$(jq -r .state <<<\"$J\")\n"))
    expect("an emptiness test alone does not count as a field test", rc == 1, out)
    rc, out = run_on(step("J=$(gh pr view 1 --json number,state)\njq -e 'has(\"state\")' <<<\"$J\" >/dev/null || exit 1\nS=$(jq -r .state <<<\"$J\")\n"))
    expect("a `has(...)` test is accepted", rc == 0, out)

    # 5 python
    py = (
        "jobs:\n  j:\n    steps:\n      - name: s\n        run: |\n          python3 - <<'EOF'\n"
        "          import subprocess\n"
        "          r = subprocess.run([\"gh\", \"issue\", \"list\", \"--json\", \"number\"],\n"
        "              capture_output=True, text=True)\n"
        "          print(r.stdout)\n          EOF\n"
    )
    rc, out = run_on(py)
    expect("an unchecked python call is reported", rc == 1 and "never checked" in out, out)
    rc, out = run_on(py.replace("print(r.stdout)", "assert r.returncode == 0"))
    expect("a checked python call is accepted", rc == 0, out)

    # marker
    rc, out = run_on(step("# gh-json-ok: a failure here ends the job because of set -e below\nX=$(gh pr view 1 --json state 2>/dev/null) || true\n"))
    expect("a marker with a reason is accepted", rc == 0, out)
    rc, out = run_on(step("# gh-json-ok:\nX=$(gh pr view 1 --json state 2>/dev/null) || true\n"))
    expect("a marker with no reason is not accepted", rc == 1, out)

    # a commented-out line is ignored
    rc, out = run_on(step("# X=$(gh pr view 1 --json state 2>/dev/null) || true\n"))
    expect("a comment is ignored", rc == 0, out)

    # nothing to read must not look like a pass
    with tempfile.TemporaryDirectory() as tmp:
        p = subprocess.run([sys.executable, "-I", str(_CHECK), "--strict", "--root", tmp], capture_output=True, text=True)
        expect("no workflow files is a finding, not a pass", p.returncode == 1 and "###" in p.stdout, p.stdout)

    if failures:
        print("FAILED:")
        for f in failures:
            print(" -", f)
        return 1
    print("check_gh_json_fields self-test: all cases passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
