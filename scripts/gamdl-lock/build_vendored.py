#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""Builds the one wheel MeedyaDL has to ship itself: construct 2.8.8.

GAMDL needs `pyplayready`, which needs exactly construct 2.8.8, and that
release is published on PyPI only as source code. MeedyaDL installs GAMDL in
pip's strict mode, which never builds source code, so the wheel is made here
and compiled into the app (with its MIT licence).

Nothing from the package is RUN: the files are copied out of the source
archive (whose fingerprint is checked first) into a wheel, byte for byte, with
fixed dates and no compression, so anybody can rebuild the same file and
compare it. Nothing is installed.

Usage:  build_vendored.py [--check]
"""

import argparse
import base64
import hashlib
import io
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path

NAME = "construct"
VERSION = "2.8.8"
SDIST_URL = (
    "https://files.pythonhosted.org/packages/b6/2c/"
    "66bab4fef920ef8caa3e180ea601475b2cbbe196255b18f1c58215940607/"
    "construct-2.8.8.tar.gz"
)
SDIST_SHA256 = "1b84b8147f6fd15bcf64b737c3e8ac5100811ad80c830cb4b2545140511c4157"
# The package list in the release's own setup.py.
PACKAGES = (
    "construct",
    "construct.lib",
    "construct.examples.formats",
    "construct.examples.formats.data",
    "construct.examples.formats.executable",
    "construct.examples.formats.filesystem",
    "construct.examples.formats.graphics",
    "construct.examples.protocols",
)
OUTPUT = (
    Path(__file__).resolve().parents[2]
    / "src-tauri"
    / "gamdl-locks"
    / "wheels"
    / f"{NAME}-{VERSION}-py3-none-any.whl"
)


def fetch_sdist() -> bytes:
    request = urllib.request.Request(SDIST_URL, headers={"User-Agent": "gamdl-lock"})
    with urllib.request.urlopen(request, timeout=60) as response:
        data = response.read()
    got = hashlib.sha256(data).hexdigest()
    if got != SDIST_SHA256:
        raise SystemExit(f"The source archive's fingerprint is {got}, not {SDIST_SHA256}.")
    return data


def build(sdist: bytes) -> bytes:
    root = f"{NAME}-{VERSION}/"
    folders = {p.replace(".", "/") for p in PACKAGES}
    files: dict[str, bytes] = {}
    license_text = b""
    with tarfile.open(fileobj=io.BytesIO(sdist), mode="r:gz") as archive:
        for member in archive.getmembers():
            if not member.isfile() or not member.name.startswith(root):
                continue
            path = member.name[len(root) :]
            folder = path.rpartition("/")[0]
            if path == "LICENSE":
                license_text = archive.extractfile(member).read()
            elif path.endswith(".py") and folder in folders:
                files[path] = archive.extractfile(member).read()
    info = f"{NAME}-{VERSION}.dist-info"
    files[f"{info}/LICENSE"] = license_text
    files[f"{info}/METADATA"] = (
        f"Metadata-Version: 2.1\nName: {NAME}\nVersion: {VERSION}\n"
        "Summary: A powerful declarative parser/builder for binary data\nLicense: MIT\n"
    ).encode()
    files[f"{info}/WHEEL"] = (
        b"Wheel-Version: 1.0\nGenerator: meedyadl-build-vendored\n"
        b"Root-Is-Purelib: true\nTag: py3-none-any\n"
    )
    record = []
    for path in sorted(files):
        digest = base64.urlsafe_b64encode(hashlib.sha256(files[path]).digest()).rstrip(b"=")
        record.append(f"{path},sha256={digest.decode()},{len(files[path])}")
    record.append(f"{info}/RECORD,,")
    files[f"{info}/RECORD"] = ("\n".join(record) + "\n").encode()

    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_STORED) as wheel:
        for path in sorted(files):
            entry = zipfile.ZipInfo(path, date_time=(1980, 1, 1, 0, 0, 0))
            entry.create_system = 3
            entry.external_attr = 0o100644 << 16
            wheel.writestr(entry, files[path])
    return out.getvalue()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail unless the file is unchanged")
    args = parser.parse_args()
    wheel = build(fetch_sdist())
    if args.check:
        if not OUTPUT.is_file() or OUTPUT.read_bytes() != wheel:
            print(f"{OUTPUT} does not match a rebuild from the source archive.", file=sys.stderr)
            return 1
        print("The shipped construct wheel matches a rebuild.")
        return 0
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_bytes(wheel)
    print(f"{OUTPUT}\nsha256 {hashlib.sha256(wheel).hexdigest()}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
