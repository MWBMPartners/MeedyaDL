#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""Offline self-test for gamdl_live_smoke.py.

Needs no network, no GAMDL and no wrapper: it checks the pure helpers (version
era, the Wrapper v2 1.x /info rules, the GAMDL 4 command line) and that
the script cannot start anything unless invoked. Run:

    python3 -I scripts/smoke-tests/test_gamdl_live_smoke.py
"""

import importlib.util
import re
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("gamdl_live_smoke", HERE / "gamdl_live_smoke.py")
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)  # importing must not run anything

GOOD_INFO = {
    "version": "1.0.0",
    "protocol_version": 1,
    "architecture": "arm64-v8a",
    "profile": "apple-music-1109-arm64-v8a",
    "context_supported": True,
    "context_format": "temari",
    "decryption": "client_side",
}


class Versions(unittest.TestCase):
    def test_eras(self):
        self.assertFalse(smoke.is_v4("3.9.1"))
        self.assertTrue(smoke.is_v4("4.0.2"))
        self.assertFalse(smoke.uses_session_wrapper("4.0.2"))
        self.assertTrue(smoke.uses_session_wrapper("4.1.0"))
        self.assertTrue(smoke.uses_session_wrapper("4.1.1"))
        self.assertEqual(smoke.version_tuple("4.1.1rc1"), (4, 1, 1))
        self.assertEqual(smoke.version_tuple("junk"), ())


class WrapperInfo(unittest.TestCase):
    def test_good(self):
        for gamdl in ("4.1.0", "4.1.1", "4.1.2"):
            self.assertEqual(smoke.validate_wrapper_info(GOOD_INFO, gamdl), [], gamdl)

    def test_exact_version_below_4_1_2(self):
        newer = dict(GOOD_INFO, version="1.0.1")
        for gamdl in ("4.1.0", "4.1.1"):
            problems = smoke.validate_wrapper_info(newer, gamdl)
            self.assertEqual(len(problems), 1, gamdl)
            self.assertIn("needs exactly 1.0.0", problems[0])

    def test_any_finished_1x_from_4_1_2(self):
        for gamdl in ("4.1.2", "4.2.0"):
            for good in ("1.0.0", "1.0.1", "1.1.0", "1.99.42"):
                info = dict(GOOD_INFO, version=good)
                self.assertEqual(smoke.validate_wrapper_info(info, gamdl), [], good)
            for bad in (
                "0.9.9", "2.0.0", "1.0.1-rc.1", "1.01.0", "1.0.01", "1.1", "1.0.0.0",
                " 1.0.1", "1.0.1 ", "1.0.1\n", "01.0.0", "v1.0.0", "1.0.\uff11", "", None, 1,
            ):
                info = dict(GOOD_INFO, version=bad)
                problems = smoke.validate_wrapper_info(info, gamdl)
                self.assertEqual(len(problems), 1, repr(bad))
                self.assertIn("1.0.0 or a newer 1.x release", problems[0])

    def test_test_release_of_gamdl_is_unknown(self):
        for gamdl in ("4.1.2rc1", "4.1.1rc1", "4.1.2.dev0", "4", ""):
            self.assertFalse(smoke.is_finished_version(gamdl), gamdl)
            for wrapper in ("1.0.0", "1.0.1"):
                self.assertFalse(smoke.accepts_wrapper_version(wrapper, gamdl), gamdl)
            self.assertIn("unknown", smoke.wrapper_requirement_label(gamdl))
        for gamdl in ("3.6", "4.1.2"):
            self.assertTrue(smoke.is_finished_version(gamdl), gamdl)

    def test_each_failure(self):
        for key, bad in [
            ("version", "0.0.2"),
            ("protocol_version", "1"),
            ("protocol_version", True),
            ("architecture", "x86"),
            ("profile", "apple-music-1109-x86_64"),
            ("context_supported", "yes"),
            ("context_format", "other"),
            ("decryption", "server_side"),
        ]:
            info = dict(GOOD_INFO, **{key: bad})
            for gamdl in ("4.1.1", "4.1.2"):
                self.assertTrue(smoke.validate_wrapper_info(info, gamdl), key)
        self.assertTrue(smoke.validate_wrapper_info("nope", "4.1.2"))

    def test_only_read_only_paths(self):
        self.assertEqual(smoke.WRAPPER_1_0_READ_ONLY_PATHS, ("/health", "/info", "/session"))
        # No code line may build a request to the credentials, restore or
        # close routes (comments and docstrings may name them).
        code = (HERE / "gamdl_live_smoke.py").read_text(encoding="utf-8")
        for line in code.splitlines():
            if line.lstrip().startswith("#"):
                continue
            if re.search(r'base \+ "/session/', line) or "session/credentials" in line and "base" in line:
                self.fail(f"forbidden wrapper route in code: {line}")


class V4Command(unittest.TestCase):
    def build(self, version, wrapper=None, cookies=None):
        return smoke.build_gamdl_v4_cmd(
            Path("/py"), "https://music.apple.com/us/song/x/1", Path("/out"), "alac", version, cookies, wrapper
        )

    def test_wrapper_4_1_has_no_decrypt_options(self):
        cmd = self.build("4.1.1", wrapper={"url": "http://127.0.0.1:8080", "decrypt": "127.0.0.1:10020"})
        self.assertEqual(cmd[1:3], ["-c", smoke.GAMDL_V4_LAUNCHER])
        self.assertIn("--no-config", cmd)
        self.assertEqual(cmd[cmd.index("rip") - 1], "--no-config")
        self.assertIn("--wrapper-url", cmd)
        self.assertNotIn("--wrapper-decrypt-host", cmd)
        self.assertNotIn("--wrapper-decrypt-port", cmd)
        self.assertEqual(cmd[cmd.index("--auth-mode") + 1], "wrapper")
        self.assertEqual(cmd[-1], "https://music.apple.com/us/song/x/1")

    def test_wrapper_4_0_sends_decrypt_options(self):
        cmd = self.build("4.0.2", wrapper={"url": "http://127.0.0.1", "decrypt": "127.0.0.1:10020"})
        self.assertEqual(cmd[cmd.index("--wrapper-decrypt-host") + 1], "127.0.0.1")
        self.assertEqual(cmd[cmd.index("--wrapper-decrypt-port") + 1], "10020")

    def test_cookies_and_always_flags(self):
        cmd = self.build("4.1.1", cookies=Path("/c.txt"))
        self.assertEqual(cmd[cmd.index("--auth-mode") + 1], "cookies")
        self.assertEqual(cmd[cmd.index("--cookies-path") + 1], "/c.txt")
        for flag in ("--no-progress", "--no-database", "--no-tracebacks"):
            self.assertIn(flag, cmd)
        self.assertNotIn("--ffmpeg-path", cmd)


class Safety(unittest.TestCase):
    def test_untested_version_needs_flag(self):
        self.assertEqual(smoke.main(["--url", "https://x", "--expect-version", "4.1.1", "--mode", "nonwrapper", "--cookies", "c"]), 2)

    def test_test_release_is_refused_with_a_clear_message(self):
        import contextlib
        import io
        out = io.StringIO()
        with contextlib.redirect_stderr(out), contextlib.redirect_stdout(out):
            code = smoke.main([
                "--url", "https://x", "--expect-version", "4.1.2rc1", "--allow-untested",
                "--mode", "nonwrapper", "--cookies", "c",
            ])
        self.assertEqual(code, 2)
        self.assertIn("not a finished release", out.getvalue())

    def test_missing_args_stop_before_anything_runs(self):
        self.assertEqual(smoke.main(["--url", "https://x", "--mode", "wrapper"]), 2)

    def test_v4_env_drops_gamdl_variables(self):
        import os
        os.environ["GAMDL_SMOKE_TEST_ONLY"] = "1"
        try:
            self.assertNotIn("GAMDL_SMOKE_TEST_ONLY", smoke.v4_env())
        finally:
            del os.environ["GAMDL_SMOKE_TEST_ONLY"]


if __name__ == "__main__":
    unittest.main()
