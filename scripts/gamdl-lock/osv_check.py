#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""Asks OSV (osv.dev) about every package and version in the GAMDL file lists.

Prints one line per known fault and exits 1 if there are any. Only public
package names and versions are sent.
"""

import json
import re
import sys
import urllib.request
from pathlib import Path

LOCK_DIR = Path(__file__).resolve().parents[2] / "src-tauri" / "gamdl-locks"


def pins() -> dict:
    found: dict = {}
    # GAMDL's lists, and the other engines' (#1584).
    paths = sorted(LOCK_DIR.glob("gamdl-*.txt"))
    paths += sorted(LOCK_DIR.parent.glob("engine-locks/*/*.txt"))
    for path in paths:
        for name, version in re.findall(
            r"^([A-Za-z0-9._-]+)==([^\s;\\]+)", path.read_text(encoding="utf-8"), re.M
        ):
            found.setdefault((name, version), []).append(path.stem)
    return found


def main() -> int:
    everything = pins()
    if not everything:
        print("No pinned packages.")
        return 0
    queries = [
        {"package": {"name": name, "ecosystem": "PyPI"}, "version": version}
        for name, version in everything
    ]
    request = urllib.request.Request(
        "https://api.osv.dev/v1/querybatch",
        data=json.dumps({"queries": queries}).encode(),
        headers={"Content-Type": "application/json", "User-Agent": "gamdl-lock"},
    )
    with urllib.request.urlopen(request, timeout=120) as response:
        results = json.load(response)["results"]
    if len(results) != len(queries):
        raise SystemExit("OSV did not answer for every package.")
    faults = 0
    for (name, version), result in zip(everything, results):
        ids = [v["id"] for v in result.get("vulns", [])]
        if ids:
            faults += 1
            lists = ", ".join(everything[(name, version)])
            print(f"- {name} {version}: {', '.join(ids)} (in {lists})")
    if faults:
        return 1
    print(f"OSV knows of no fault in {len(queries)} pinned packages.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
