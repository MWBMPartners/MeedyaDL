#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
Checks the GAMDL file lists in `src-tauri/gamdl-locks/`.

MeedyaDL installs a GAMDL version it chooses by itself only from a list that
names every package at one exact version with the fingerprint of every file it
will accept. Without a list the person is asked first. This check fails when:

  * a version the app names by itself has no list;
  * a list exists for a refused release or a major version it cannot start;
  * the index and the list files do not match one to one;
  * a list holds anything but `name==version [; marker]` and fingerprints;
  * a version does not cover the computers it is installed on for the Python
    MeedyaDL downloads, or a gap has no reason;
  * the wheel MeedyaDL ships does not match its fingerprint in a list.

Standard library only. Findings are `  • path:line -- message` under a `###`
heading (the pull-request workflow drops findings without one).

Usage: check_gamdl_locks.py [--strict] [--root DIR]
"""

from __future__ import annotations

import argparse
import hashlib
import re
import sys
import tomllib
from pathlib import Path

LOCKS = Path("src-tauri/gamdl-locks")
TOOL_VERSIONS = Path("src-tauri/tool-versions.toml")
CAPABILITIES = Path("src-tauri/src/services/gamdl_capabilities.rs")
PORTABLE_PYTHON = "3.12"
# piwheels builds only for the Pythons Raspberry Pi OS ships.
ARMV7_PYTHONS = ("3.11", "3.13")
ALL_PLATFORMS = (
    "macos",
    "windows-x86_64",
    "windows-aarch64",
    "linux-x86_64",
    "linux-aarch64",
    "linux-armv7",
)

PIN = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*==[0-9][A-Za-z0-9.+!]*( ; [^\\]+?)?( \\)?$")
HASH = re.compile(r"^    --hash=sha256:[0-9a-f]{64}( \\)?$")


def version_tuple(text: str) -> tuple:
    return tuple(int(p) for p in re.findall(r"\d+", text))


def named_versions(root: Path, findings: list) -> dict:
    """Versions the app installs by itself, each with the reason."""
    wanted: dict = {}
    data = tomllib.loads((root / TOOL_VERSIONS).read_text(encoding="utf-8"))["gamdl"]
    wanted[data["recommended_version"]] = "the recommended version"
    wanted.setdefault(data["maximum_tested_version"], "the highest tested version")
    for platform, version in data.get("platform_ceilings", {}).items():
        wanted.setdefault(version, f"the limit for {platform}")
    source = (root / CAPABILITIES).read_text(encoding="utf-8")
    v1 = re.search(r'LAST_WRAPPER_V1_VERSION: &str = "([^"]+)"', source)
    if v1:
        wanted.setdefault(v1.group(1), "the last Wrapper v1 release")
    else:
        findings.append(f"{CAPABILITIES}:1 -- LAST_WRAPPER_V1_VERSION was not found")
    for _, fixed in refused(source):
        if version_tuple(fixed)[0] >= 4:
            wanted.setdefault(fixed, "the release that fixes a refused GAMDL 4")
    return wanted


def refused(source: str) -> list:
    """(version, fixed_in) for every entry of KNOWN_BAD_VERSIONS."""
    start = source.find("pub const KNOWN_BAD_VERSIONS")
    if start < 0:
        return []
    block = source[start : source.find("\n];", start)]
    return re.findall(r'version: "([^"]+)".*?fixed_in: "([^"]+)"', block, re.S)


def highest_major(source: str) -> int:
    found = re.search(r"HIGHEST_DRIVABLE_MAJOR: u32 = (\d+)", source)
    return int(found.group(1)) if found else 4


def check_format(path: Path, text: str, shown: str, findings: list) -> None:
    lines = text.splitlines()
    open_entry = False
    pins = 0
    for number, line in enumerate(lines, 1):
        if HASH.match(line) and open_entry:
            open_entry = line.endswith("\\")
        elif PIN.match(line) and not open_entry:
            pins += 1
            if not line.endswith("\\"):
                findings.append(f"{shown}:{number} -- a package without a fingerprint")
            open_entry = line.endswith("\\")
        else:
            findings.append(f"{shown}:{number} -- not a pinned package or a fingerprint")
            open_entry = False
    if open_entry:
        findings.append(f"{shown}:{len(lines)} -- the last line ends with a continuation")
    if not pins:
        findings.append(f"{shown}:1 -- the list is empty")


def check_vendored(root: Path, name: str, text: str, shown: str, findings: list) -> None:
    entries = re.findall(r"^(construct)==([0-9.]+)[^\n]*\n((?:    --hash[^\n]*\n?)+)", text, re.M)
    for package, version, hashes in entries:
        wheel = root / LOCKS / "wheels" / f"{package}-{version}-py3-none-any.whl"
        if not wheel.is_file():
            findings.append(f"{shown}:1 -- {wheel.name} is not shipped")
            continue
        digest = hashlib.sha256(wheel.read_bytes()).hexdigest()
        if re.findall(r"sha256:([0-9a-f]{64})", hashes) != [digest]:
            findings.append(f"{shown}:1 -- {wheel.name} does not match its fingerprint")


def check(root: Path) -> list:
    findings: list = []
    index_path = root / LOCKS / "index.toml"
    index_shown = str(LOCKS / "index.toml")
    if not index_path.is_file():
        return [f"{index_shown}:1 -- the index is missing"]
    try:
        entries = tomllib.loads(index_path.read_text(encoding="utf-8"))["lock"]
    except (tomllib.TOMLDecodeError, KeyError) as error:
        return [f"{index_shown}:1 -- the index cannot be read: {error}"]
    listed = [e["version"] for e in entries]
    if len(set(listed)) != len(listed):
        findings.append(f"{index_shown}:1 -- a version is listed twice")

    on_disk = {p.name[len("gamdl-") : -len(".txt")] for p in (root / LOCKS).glob("gamdl-*.txt")}
    for version in sorted(on_disk - set(listed)):
        findings.append(f"{LOCKS}/gamdl-{version}.txt:1 -- not in the index")
    for version in sorted(set(listed) - on_disk):
        findings.append(f"{index_shown}:1 -- GAMDL {version} has no list file")

    source = (root / CAPABILITIES).read_text(encoding="utf-8")
    bad = {v for v, _ in refused(source)}
    major = highest_major(source)
    for version in listed:
        if version in bad:
            findings.append(f"{index_shown}:1 -- GAMDL {version} is refused but has a list")
        if version_tuple(version)[0] > major:
            findings.append(f"{index_shown}:1 -- GAMDL {version} cannot be started but has a list")

    for version, why in named_versions(root, findings).items():
        if version not in listed:
            findings.append(f"{index_shown}:1 -- GAMDL {version} ({why}) has no list")

    data = tomllib.loads((root / TOOL_VERSIONS).read_text(encoding="utf-8"))["gamdl"]
    ceilings = data.get("platform_ceilings", {})
    for entry in entries:
        version = entry["version"]
        covers = entry.get("covers", {})
        routine = [p for p, v in ceilings.items() if v == version]
        if version == data["recommended_version"]:
            routine += [p for p in ALL_PLATFORMS if p not in ceilings]
        for platform in routine:
            needed = ARMV7_PYTHONS if platform == "linux-armv7" else (PORTABLE_PYTHON,)
            for minor in needed:
                if minor not in covers.get(platform, []):
                    findings.append(
                        f"{index_shown}:1 -- GAMDL {version} does not cover {platform} Python {minor}"
                    )
        for key, reason in entry.get("gaps", {}).items():
            if not reason.strip():
                findings.append(f"{index_shown}:1 -- GAMDL {version}: gap '{key}' has no reason")
        path = root / LOCKS / f"gamdl-{version}.txt"
        if path.is_file():
            shown = f"{LOCKS}/{path.name}"
            text = path.read_text(encoding="utf-8")
            check_format(path, text, shown, findings)
            check_vendored(root, version, text, shown, findings)
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description="Check the GAMDL file lists.")
    parser.add_argument("--strict", action="store_true")
    parser.add_argument("--root", default=Path(__file__).resolve().parents[2], type=Path)
    args = parser.parse_args()
    try:
        findings = check(args.root)
    except (OSError, KeyError, tomllib.TOMLDecodeError) as error:
        findings = [f"{LOCKS}:1 -- the check could not run: {error!r}"]
    if not findings:
        print("GAMDL file lists: no problems found.")
        return 0
    print("### GAMDL file lists")
    for finding in findings:
        print(f"  • {finding}")
    return 1 if args.strict else 0


if __name__ == "__main__":
    sys.exit(main())
