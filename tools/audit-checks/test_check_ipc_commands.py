#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""
tools/audit-checks/test_check_ipc_commands.py
=============================================

Tests for the "registered but never called" rule in `check_ipc_commands.py`:
a clean tree reports nothing, a planted command with no caller and no
recorded reason is caught, and a stale allowlist entry is caught.

Pure stdlib, no pytest. Run: `python3 tools/audit-checks/test_check_ipc_commands.py`
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("check_ipc_commands", HERE / "check_ipc_commands.py")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

failures: list[str] = []


def run_check() -> str:
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        mod.check()
    return buf.getvalue()


def expect(name: str, cond: bool) -> None:
    if not cond:
        failures.append(name)


# Clean tree: nothing reported, and the output uses no finding heading.
clean = run_check()
expect("clean tree prints OK", "OK —" in clean)
expect("clean tree has no ### heading", "###" not in clean)

# Planted fault: a command with no caller and no reason must be caught.
orig_defined = mod.collect_defined_commands
mod.collect_defined_commands = lambda: {**orig_defined(), "planted_unused_cmd": ("src-tauri/src/x.rs", 1)}
orig_registered = mod.collect_registered_commands
mod.collect_registered_commands = lambda: set(orig_registered()) | {"planted_unused_cmd"}
planted = run_check()
expect("planted fault is caught", "planted_unused_cmd" in planted and "no reason recorded" in planted)
expect("planted fault uses bullet format", "  • " in planted and "### " in planted)
mod.collect_defined_commands = orig_defined
mod.collect_registered_commands = orig_registered

# Stale entry: an allowlisted name that is no longer unreachable is caught.
mod.UNREACHABLE_BY_DESIGN["not_a_real_cmd"] = "test"
stale = run_check()
expect("stale entry is caught", "not_a_real_cmd" in stale and "no longer true" in stale)
del mod.UNREACHABLE_BY_DESIGN["not_a_real_cmd"]

# The eight reserved commands (D-132) stay on the list, except the one that
# no longer exists in the code.
for name in (
    "check_cross_platform", "detect_service", "fetch_syllable_lyrics",
    "get_crash_report", "list_library_gaps_cmd", "search_activity_log_db",
    "upsert_known_track_cmd",
):
    expect(f"{name} on allowlist", name in mod.UNREACHABLE_BY_DESIGN)

if failures:
    print("FAIL:\n  " + "\n  ".join(failures))
    sys.exit(1)
print("OK — all check_ipc_commands tests passed")
