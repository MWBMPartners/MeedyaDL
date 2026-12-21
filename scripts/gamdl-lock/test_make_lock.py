# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""Self-test: `--package` changes where the lists live and nothing for GAMDL.

Run: python3 -I scripts/gamdl-lock/test_make_lock.py   (needs no network)
"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import make_lock  # noqa: E402


class PackageOption(unittest.TestCase):
    def tearDown(self):
        make_lock.configure("gamdl")

    def test_gamdl_is_the_default_and_keeps_its_places(self):
        make_lock.configure("gamdl")
        self.assertEqual(make_lock.LOCK_DIR.name, "gamdl-locks")
        self.assertEqual(make_lock.lock_path("3.9.1").name, "gamdl-3.9.1.txt")
        self.assertIn("Which GAMDL versions", make_lock.HEADER)

    def test_votify_has_its_own_folder_and_names(self):
        make_lock.configure("votify")
        self.assertEqual(make_lock.LOCK_DIR.parts[-2:], ("engine-locks", "votify"))
        self.assertEqual(make_lock.lock_path("1.9.9").name, "votify-1.9.9.txt")
        self.assertIn("Which votify versions", make_lock.HEADER)

    def test_the_shipped_wheel_is_still_found_in_the_gamdl_folder(self):
        make_lock.configure("votify")
        self.assertEqual(make_lock.WHEEL_DIR.parts[-2:], ("gamdl-locks", "wheels"))

    def test_votify_is_listed_only_for_the_named_computers(self):
        make_lock.configure("votify")
        self.assertEqual(
            make_lock.routine_platforms("1.9.9"),
            ["macos", "windows-x86_64", "linux-x86_64", "linux-aarch64"],
        )
        self.assertEqual(make_lock.routine_platforms("1.9.0"), [])


if __name__ == "__main__":
    unittest.main()
