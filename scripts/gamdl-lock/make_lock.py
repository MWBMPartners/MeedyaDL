#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""Makes MeedyaDL's checked file list ("lock") for one GAMDL version.

    make_lock.py 3.9.1                  # make it, resolving as of now
    make_lock.py 3.9.1 --date 2026-12-09
    make_lock.py --check 3.9.1          # remake with the recorded date and uv, and compare
    make_lock.py --check --all

A list names every package GAMDL needs at one exact version, with the SHA-256
fingerprint of every file MeedyaDL will accept for it. It is written to
src-tauri/gamdl-locks/ and compiled into the app. See
docs/plans/2026-12-10-verified-gamdl-installs-design.md.

Nothing is installed anywhere. The script runs `uv pip compile` (which only
works out versions) and reads the public package pages on PyPI and piwheels.

Needs: uv (the version in UV_VERSION) and Python 3.11+. The `packaging`
library is used if it is there, else the copy inside pip.
"""

import argparse
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

try:
    from packaging import markers, tags, utils
except ImportError:  # pip carries its own copy of the same library
    from pip._vendor.packaging import markers, tags, utils

# The uv release the lists are made with. A newer uv can give a different
# answer, so a list records the one used.
UV_VERSION = "0.13.13"

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
# GAMDL's lists are the default. `--package votify` (#1584) makes the lists
# for another engine: they live in src-tauri/engine-locks/<package>/, and the
# one wheel MeedyaDL ships itself is still found in the GAMDL folder.
PACKAGE = "gamdl"
WHEEL_DIR = ROOT / "src-tauri" / "gamdl-locks" / "wheels"
LOCK_DIR = ROOT / "src-tauri" / "gamdl-locks"
INDEX = LOCK_DIR / "index.toml"


def configure(package: str) -> None:
    """Points every path and lookup below at `package`."""
    global PACKAGE, LOCK_DIR, INDEX, HEADER
    PACKAGE = package
    if package == "gamdl":
        LOCK_DIR = ROOT / "src-tauri" / "gamdl-locks"
    else:
        LOCK_DIR = ROOT / "src-tauri" / "engine-locks" / package
    INDEX = LOCK_DIR / "index.toml"
    HEADER = HEADER_TEXT if package == "gamdl" else HEADER_TEXT.replace("GAMDL", package)

TOOL_VERSIONS = ROOT / "src-tauri" / "tool-versions.toml"

# Packages MeedyaDL ships itself, because their authors publish only source
# code (see build_vendored.py).
VENDORED = {"construct"}

HEADER_TEXT = """\
# Which GAMDL versions MeedyaDL has a checked file list for.
# Written by scripts/gamdl-lock/make_lock.py -- do not edit by hand.
"""
HEADER = HEADER_TEXT


def fetch_json(url: str) -> dict:
    request = urllib.request.Request(url, headers={"User-Agent": "gamdl-lock"})
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)


def version_tuple(text: str) -> tuple:
    return tuple(int(part) for part in text.split("."))


def load_targets() -> dict:
    return tomllib.loads((HERE / "targets.toml").read_text(encoding="utf-8"))


def platform_ceilings() -> dict:
    data = tomllib.loads(TOOL_VERSIONS.read_text(encoding="utf-8"))
    return data[PACKAGE].get("platform_ceilings", {})


def allowed_platforms(version: str, targets: dict) -> list:
    """The computers this GAMDL version may be installed on at all."""
    ceilings = platform_ceilings()
    return [
        t
        for t in targets["target"]
        if t["id"] not in ceilings
        or version_tuple(version) <= version_tuple(ceilings[t["id"]])
    ]


def platform_tags(target: dict, targets: dict) -> list:
    arch = target["arch"]
    if target["sys_platform"] == "darwin":
        floor = version_tuple(targets["macos_floor"])
        return list(tags.mac_platforms(floor, arch))
    if target["sys_platform"] == "win32":
        return [f"win_{arch}"]
    major, minor = version_tuple(targets["glibc_floor"])
    found = [f"manylinux_{major}_{m}_{arch}" for m in range(minor, 4, -1)]
    found.append(f"manylinux2014_{arch}")
    if arch == "x86_64":
        found += [f"manylinux2010_{arch}", f"manylinux1_{arch}"]
    if target.get("piwheels"):
        found.append(f"linux_{arch}")
    return found


def interpreter_tags(minor: str, platforms: list) -> set:
    number = version_tuple(minor)
    name = f"cp{number[0]}{number[1]}"
    found = set(tags.cpython_tags(number, abis=[name, "abi3", "none"], platforms=platforms))
    found |= set(tags.compatible_tags(number, interpreter=name, platforms=platforms))
    return found


def marker_environment(target: dict, minor: str) -> dict:
    # The last patch release of the minor series: no marker here depends on it.
    return {
        "implementation_name": "cpython",
        "implementation_version": f"{minor}.99",
        "os_name": target["os_name"],
        "platform_machine": target["platform_machine"],
        "platform_python_implementation": "CPython",
        "platform_release": "",
        "platform_system": target["platform_system"],
        "platform_version": "",
        "python_full_version": f"{minor}.99",
        "python_version": minor,
        "sys_platform": target["sys_platform"],
        "extra": "",
    }


def find_uv() -> str:
    uv = shutil.which("uv")
    if not uv:
        raise SystemExit("uv was not found on PATH.")
    got = subprocess.run([uv, "--version"], capture_output=True, text=True, check=True).stdout
    if got.split()[1] != UV_VERSION:
        raise SystemExit(f"uv {UV_VERSION} is needed (the lists are made with it); found {got}")
    return uv


def resolve(version: str, extras: list, date: str, work: Path) -> list:
    """`uv pip compile`: returns (name, version, marker, {hashes}) per line."""
    requirement = (
        f"{PACKAGE}[{','.join(extras)}]=={version}" if extras else f"{PACKAGE}=={version}"
    )
    (work / "in.txt").write_text(requirement + "\n", encoding="utf-8")
    command = [
        find_uv(), "pip", "compile", "--universal", "--python-version", "3.10",
        "--only-binary", ":all:", "--exclude-newer", f"{date}T00:00:00Z",
        "--generate-hashes", "--no-header", "--no-annotate",
        "--default-index", "https://pypi.org/simple",
        "--find-links", str(WHEEL_DIR), "--cache-dir", str(work / "cache"),
        "--no-config", "in.txt", "-o", "out.txt",
    ]  # fmt: skip
    constraints = HERE / "constraints" / f"{version}.txt"
    if constraints.is_file():
        command += ["--constraint", str(constraints)]
    environment = {**os.environ, "UV_PYTHON_DOWNLOADS": "never"}
    run = subprocess.run(command, cwd=work, env=environment, capture_output=True, text=True)
    if run.returncode != 0:
        raise SystemExit(f"uv could not work out GAMDL {version}:\n{run.stderr}")
    text = (work / "out.txt").read_text(encoding="utf-8").replace("\\\n", " ")
    lines = []
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        hashes = set(re.findall(r"--hash=sha256:([0-9a-f]{64})", line))
        requirement = line.split("--hash")[0].strip()
        spec, _, marker = requirement.partition(";")
        name, _, pinned = spec.strip().partition("==")
        lines.append((utils.canonicalize_name(name), pinned.strip(), marker.strip(), hashes))
    return lines


def wheel_tags(filename: str) -> set:
    return set(utils.parse_wheel_filename(filename)[3])


def pypi_wheels(name: str, version: str, date: str, resolved: set) -> list:
    """(filename, sha256, size) of every wheel PyPI had for this release by `date`."""
    data = fetch_json(f"https://pypi.org/pypi/{name}/{version}/json")
    found = []
    for item in data["urls"]:
        if item["packagetype"] != "bdist_wheel":
            continue
        if item["upload_time_iso_8601"] >= f"{date}T00:00:00Z":
            continue
        digest = item["digests"]["sha256"]
        if digest not in resolved:
            raise SystemExit(
                f"{item['filename']}: PyPI's fingerprint {digest} is not among uv's. Stopping."
            )
        found.append((item["filename"], digest, item["size"]))
    return found


def piwheels_wheels(name: str, version: str) -> list:
    try:
        data = fetch_json(f"https://www.piwheels.org/project/{name}/json/")
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return []
        raise
    files = data.get("releases", {}).get(version, {}).get("files", {})
    return [
        (filename, info["filehash"], info.get("filesize") or 0)
        for filename, info in files.items()
        if filename.endswith("_armv7l.whl")
    ]


def vendored_wheels(name: str, version: str, resolved: set) -> list:
    import hashlib

    found = []
    for path in WHEEL_DIR.glob(f"{name}-{version}-*.whl"):
        data = path.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if digest not in resolved:
            raise SystemExit(f"{path.name}: its fingerprint is not among uv's. Stopping.")
        found.append((path.name, digest, len(data)))
    return found


def make(version: str, date: str, previous: set | None) -> tuple:
    """Returns (list text, index entry). `previous` is set in --check mode: the
    piwheels fingerprints already listed, so that a build piwheels adds later
    does not read as a change."""
    targets = load_targets()
    extras = ["widevine"] if version_tuple(version)[0] >= 4 else []
    allowed = allowed_platforms(version, targets)
    with tempfile.TemporaryDirectory() as folder:
        resolved = resolve(version, extras, date, Path(folder))

    pairs = {}
    for target in allowed:
        platforms = platform_tags(target, targets)
        for minor in targets["pythons"]:
            pairs[(target["id"], minor)] = (
                interpreter_tags(minor, platforms),
                marker_environment(target, minor),
            )

    out = []
    missing: dict = {pair: [] for pair in pairs}
    sizes: dict = {pair: 0 for pair in pairs}
    for name, pinned, marker_text, hashes in resolved:
        applies = [
            pair
            for pair, (_, env) in pairs.items()
            if not marker_text or markers.Marker(marker_text).evaluate(env)
        ]
        if not applies:
            continue
        if name in VENDORED:
            files = vendored_wheels(name, pinned, hashes)
        else:
            files = pypi_wheels(name, pinned, date, hashes)
            if any(pair[0] == "linux-armv7" for pair in applies):
                extra = piwheels_wheels(name, pinned)
                if previous is not None:
                    extra = [f for f in extra if f[1] in previous]
                files += extra
        kept = {}
        for pair in applies:
            usable = [f for f in files if wheel_tags(f[0]) & pairs[pair][0]]
            if usable:
                sizes[pair] += max(f[2] for f in usable)
                for filename, digest, _ in usable:
                    kept[digest] = filename
            else:
                missing[pair].append(f"{name} {pinned}")
        if not kept:
            raise SystemExit(f"No file of {name} {pinned} fits any computer. Stopping.")
        head = f"{name}=={pinned}" + (f" ; {marker_text}" if marker_text else "")
        out.append(head + "".join(f" \\\n    --hash=sha256:{d}" for d in sorted(kept)))

    covers = {}
    gaps = {}
    for target in allowed:
        good = [m for m in targets["pythons"] if not missing[(target["id"], m)]]
        if good:
            covers[target["id"]] = good
        for minor in targets["pythons"]:
            lacking = missing[(target["id"], minor)]
            if lacking:
                gaps[f"{target['id']} {minor}"] = "no file for " + ", ".join(lacking)
    for target in targets["target"]:
        if target not in allowed:
            ceiling = platform_ceilings()[target["id"]]
            gaps[target["id"]] = f"held at GAMDL {ceiling} or older"

    require_routine(version, covers, targets)
    entry = {
        "version": version,
        "extras": extras,
        "exclude_newer": date,
        "uv_version": UV_VERSION,
        "download_bytes": max((sizes[p] for p in pairs if not missing[p]), default=0),
        "attestation": attestation(version),
        "covers": covers,
        "gaps": gaps,
    }
    return "\n".join(out) + "\n", entry


def routine_platforms(version: str) -> list:
    """The computers MeedyaDL installs this version on by itself."""
    data = tomllib.loads(TOOL_VERSIONS.read_text(encoding="utf-8"))[PACKAGE]
    ceilings = data.get("platform_ceilings", {})
    if "routine_platforms" in data:
        # An engine offered only on some computers names them (votify: no
        # list can exist where its `unicorn` package has no file).
        return list(data["routine_platforms"]) if version == data["recommended_version"] else []
    found = [p for p, v in ceilings.items() if v == version]
    if version == data["recommended_version"]:
        found += [
            t["id"] for t in load_targets()["target"] if t["id"] not in ceilings
        ]
    return found


def require_routine(version: str, covers: dict, targets: dict) -> None:
    for platform in routine_platforms(version):
        # piwheels builds only for the Pythons Raspberry Pi OS ships (3.11 and
        # 3.13), so a Pi cannot be covered for the Python MeedyaDL downloads.
        needed = ["3.11", "3.13"] if platform == "linux-armv7" else [targets["portable_python"]]
        lacking = [m for m in needed if m not in covers.get(platform, [])]
        if lacking:
            raise SystemExit(f"GAMDL {version} does not cover {platform} for Python {lacking}.")


def attestation(version: str) -> str:
    """Who PyPI says published gamdl's own files. Recorded, never enforced."""
    try:
        data = fetch_json(f"https://pypi.org/pypi/{PACKAGE}/{version}/json")
        filename = next(u["filename"] for u in data["urls"] if u["packagetype"] == "bdist_wheel")
        found = fetch_json(
            f"https://pypi.org/integrity/{PACKAGE}/{version}/{filename}/provenance"
        )
        publisher = found["attestation_bundles"][0]["publisher"]
        return f"{publisher['repository']} {publisher['workflow']}"
    except (urllib.error.HTTPError, KeyError, IndexError, StopIteration):
        return "none"


def read_index() -> dict:
    if not INDEX.is_file():
        return {}
    return {e["version"]: e for e in tomllib.loads(INDEX.read_text(encoding="utf-8"))["lock"]}


def toml_list(items: list) -> str:
    return "[" + ", ".join(f'"{i}"' for i in items) + "]"


def write_index(entries: dict) -> None:
    out = [HEADER]
    for version in sorted(entries, key=version_tuple):
        entry = entries[version]
        out.append("\n[[lock]]")
        out.append(f'version = "{version}"')
        out.append(f"extras = {toml_list(entry['extras'])}")
        out.append(f'exclude_newer = "{entry["exclude_newer"]}"')
        out.append(f'uv_version = "{entry["uv_version"]}"')
        out.append(f"download_bytes = {entry['download_bytes']}")
        out.append(f'attestation = "{entry["attestation"]}"')
        out.append("[lock.covers]")
        for platform, minors in entry["covers"].items():
            out.append(f"{platform} = {toml_list(minors)}")
        out.append("[lock.gaps]")
        for key, reason in entry["gaps"].items():
            out.append(f'"{key}" = "{reason}"')
    INDEX.write_text("\n".join(out) + "\n", encoding="utf-8")


def lock_path(version: str) -> Path:
    return LOCK_DIR / f"{PACKAGE}-{version}.txt"


def check(version: str, entry: dict) -> bool:
    committed = lock_path(version).read_text(encoding="utf-8")
    listed = set(re.findall(r"sha256:([0-9a-f]{64})", committed))
    text, made = make(version, entry["exclude_newer"], listed)
    same = True
    if text != committed:
        print(f"GAMDL {version}: the list differs from a remake.", file=sys.stderr)
        same = False
    for key in ("extras", "covers", "gaps", "download_bytes"):
        if made[key] != entry[key]:
            print(f"GAMDL {version}: '{key}' differs from a remake.", file=sys.stderr)
            same = False
    if made["attestation"] != entry["attestation"]:
        print(
            f"GAMDL {version}: published by {made['attestation']}, "
            f"recorded {entry['attestation']}.",
            file=sys.stderr,
        )
        same = False
    return same


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("versions", nargs="*", help="GAMDL versions, e.g. 3.9.1")
    parser.add_argument("--check", action="store_true", help="remake and compare, write nothing")
    parser.add_argument("--all", action="store_true", help="every version in the index")
    parser.add_argument("--date", help="resolve as of this day (default: today)")
    parser.add_argument(
        "--package", default="gamdl", choices=["gamdl", "votify"],
        help="which engine the lists are for (default: gamdl)",
    )
    args = parser.parse_args()
    configure(args.package)

    entries = read_index()
    versions = sorted(entries, key=version_tuple) if args.all else args.versions
    if not versions and not args.all:
        parser.error("name a version, or use --all")
    today = datetime.datetime.now(datetime.timezone.utc).date().isoformat()

    if args.check:
        results = [check(v, entries[v]) for v in versions]
        if all(results):
            print(f"{len(results)} list(s) match a remake.")
            return 0
        return 1

    for version in versions:
        text, entry = make(version, args.date or today, None)
        LOCK_DIR.mkdir(parents=True, exist_ok=True)
        lock_path(version).write_text(text, encoding="utf-8")
        entries[version] = entry
        write_index(entries)
        print(f"GAMDL {version}: {text.count('==')} packages, "
              f"{text.count('--hash=')} fingerprints, covers {entry['covers']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
