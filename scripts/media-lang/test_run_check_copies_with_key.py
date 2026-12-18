#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License (see LICENSE).
"""Tests for run_check_copies_with_key.py. No network is used."""

import os
import sys
import unittest
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import run_check_copies_with_key as w  # noqa: E402


class ContentsUrl(unittest.TestCase):
    def test_core_file_becomes_a_contents_request(self):
        raw = "https://raw.githubusercontent.com/MWBMPartners/MeedyaSuite-core/abc123/docs/standards/x y.md"
        self.assertEqual(
            w.contents_url(raw),
            "https://api.github.com/repos/MWBMPartners/MeedyaSuite-core/contents/docs/standards/x%20y.md?ref=abc123")

    def test_other_addresses_are_left_alone(self):
        self.assertIsNone(w.contents_url("https://raw.githubusercontent.com/Other/repo/abc/file"))
        self.assertIsNone(w.contents_url("https://example.com/MWBMPartners/MeedyaSuite-core/abc/file"))
        self.assertIsNone(w.contents_url("https://api.github.com/repos/MWBMPartners/MeedyaSuite-core/compare/a...b"))
        self.assertIsNone(w.contents_url("https://raw.githubusercontent.com/MWBMPartners/MeedyaSuite-core/abc"))


class FindKey(unittest.TestCase):
    def test_order(self):
        env = {"MEEDYASUITE_CORE_READ_TOKEN": "a", "GITHUB_TOKEN": "b"}
        self.assertEqual(w.find_key(env, lambda: "c"), ("a", "MEEDYASUITE_CORE_READ_TOKEN"))
        self.assertEqual(w.find_key({"GITHUB_TOKEN": "b"}, lambda: "c"), ("b", "GITHUB_TOKEN"))
        self.assertEqual(w.find_key({}, lambda: "c\n"), ("c", "gh auth token"))

    def test_github_actions_never_falls_back_to_github_token(self):
        env = {"GITHUB_ACTIONS": "true", "GITHUB_TOKEN": "b"}
        self.assertEqual(w.find_key(env, lambda: "c"), (None, None))
        env["MEEDYASUITE_CORE_READ_TOKEN"] = "a"
        self.assertEqual(w.find_key(env, lambda: "c"), ("a", "MEEDYASUITE_CORE_READ_TOKEN"))

    def test_gh_is_never_asked_in_github_actions(self):
        asked = []
        got = w.find_key({"GITHUB_ACTIONS": "true"}, lambda: asked.append(1) or "c")
        self.assertEqual(got, (None, None))
        self.assertEqual(asked, [])


class Handler(unittest.TestCase):
    def test_raw_request_is_rewritten_and_carries_the_key(self):
        h = w.KeyHandler("KEY")
        req = urllib.request.Request(
            "https://raw.githubusercontent.com/MWBMPartners/MeedyaSuite-core/abc/docs/a.md")
        h.https_request(req)
        self.assertTrue(req.full_url.startswith("https://api.github.com/repos/MWBMPartners/MeedyaSuite-core/contents/docs/a.md"))
        self.assertEqual(req.get_header("Accept"), "application/vnd.github.raw")
        self.assertEqual(req.get_header("Authorization"), "Bearer KEY")

    def test_api_request_gets_the_key_instead_of_the_old_one(self):
        h = w.KeyHandler("KEY")
        req = urllib.request.Request("https://api.github.com/repos/x/y/compare/a...b",
                                     headers={"Authorization": "Bearer OLD"})
        h.https_request(req)
        self.assertEqual(req.get_header("Authorization"), "Bearer KEY")

    def test_plain_http_to_the_api_host_gets_no_key(self):
        h = w.KeyHandler("KEY")
        req = urllib.request.Request("http://api.github.com/x")
        h.https_request(req)
        self.assertIsNone(req.get_header("Authorization"))
        self.assertFalse(hasattr(w.KeyHandler, "http_request"))

    def test_other_hosts_get_no_key(self):
        h = w.KeyHandler("KEY")
        req = urllib.request.Request("https://example.com/")
        h.https_request(req)
        self.assertIsNone(req.get_header("Authorization"))


if __name__ == "__main__":
    unittest.main()
