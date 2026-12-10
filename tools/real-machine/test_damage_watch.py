#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""Tests for damage_watch.py. Everything happens in throwaway folders.

    python3 tools/real-machine/test_damage_watch.py
"""

import contextlib
import io
import json
import os
import shutil
import struct
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import damage_watch as dw  # noqa: E402


def box(kind, contents):
    return struct.pack(">I4s", len(contents) + 8, kind) + contents


def fake_mp4(seconds=60, data=600_000):
    """A file with the shape of an MP4: a playing time and a block of data."""
    mvhd = bytes(12) + struct.pack(">II", 1000, int(seconds * 1000)) + bytes(80)
    sound = bytes((i % 251) + 1 for i in range(data))
    return box(b"ftyp", b"M4A " + bytes(4)) + box(b"moov", box(b"mvhd", mvhd)) + box(b"mdat", sound)


def write(path, contents):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(contents)


def read(path):
    with open(path, "rb") as f:
        return f.read()


class Base(unittest.TestCase):
    def setUp(self):
        self.temp = os.path.realpath(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.temp, True)
        self.home = self.make("home")
        self.root = self.make("downloads")
        self.keep_parent = os.path.join(self.temp, "keep")

    def make(self, *parts):
        path = os.path.join(self.temp, *parts)
        os.makedirs(path, exist_ok=True)
        return path

    def check(self, folder, platform="linux", env=None):
        return dw.check_folder(folder, home=self.home, platform=platform, env=env or {})

    def refused(self, folder, words, **kwargs):
        with self.assertRaises(dw.Refused) as caught:
            self.check(folder, **kwargs)
        self.assertIn(words, str(caught.exception))


class Refusals(Base):
    def test_an_empty_folder_is_accepted_even_with_system_clutter(self):
        self.assertEqual(self.check(self.root), self.root)
        write(os.path.join(self.root, ".DS_Store"), b"x")
        write(os.path.join(self.root, "desktop.ini"), b"x")
        self.assertEqual(self.check(self.root), self.root)

    def test_no_folder_a_missing_folder_and_a_file(self):
        self.refused("", "No folder")
        self.refused(os.path.join(self.temp, "nowhere"), "not a folder")
        write(os.path.join(self.temp, "file"), b"x")
        self.refused(os.path.join(self.temp, "file"), "not a folder")

    def test_a_folder_that_is_not_empty(self):
        for name in ("song.m4a", ".hidden", "notes.txt"):
            folder = self.make("full-" + name.strip("."))
            write(os.path.join(folder, name), b"x")
            self.refused(folder, "not empty")
        folder = self.make("full-folder")
        self.make("full-folder", "Album")
        self.refused(folder, "not empty")

    def test_the_drive_root_and_a_mounted_drive(self):
        self.refused(os.path.abspath(os.sep), "top of a drive")
        with self.assertRaises(dw.Refused):
            dw.check_folder(self.root, home=self.home, platform="linux", env={},
                            is_mount=lambda p: p == self.root)

    def test_the_home_folder_even_when_empty_and_folders_above_it(self):
        self.refused(self.home, "home folder")
        self.refused(self.temp, "home folder")

    def test_the_default_download_folder_holding_files(self):
        for platform, folder in (
            ("darwin", self.make("home", "Music", "Apple Music")),
        ):
            write(os.path.join(folder, "song.m4a"), b"x")
            self.refused(folder, "default download folder", platform=platform)

    def test_the_linux_music_folder_is_read_from_its_settings(self):
        write(os.path.join(self.home, ".config", "user-dirs.dirs"),
              b'XDG_MUSIC_DIR="$HOME/Tunes"\n')
        folder = self.make("home", "Tunes", "Apple Music")
        write(os.path.join(folder, "song.m4a"), b"x")
        self.refused(folder, "default download folder")

    def test_the_chosen_download_folder_holding_files_on_each_system(self):
        write(os.path.join(self.root, "song.m4a"), b"x")
        for platform, env in (
            ("darwin", {}),
            ("linux", {}),
            ("win32", {"APPDATA": os.path.join(self.temp, "roaming")}),
        ):
            for file in dw.settings_files(self.home, platform, env):
                write(file, json.dumps({"output_path": self.root}).encode())
                self.refused(self.root, "chosen in MeedyaDL", platform=platform, env=env)
                os.remove(file)

    def test_an_empty_chosen_download_folder_is_accepted(self):
        for file in dw.settings_files(self.home, "linux", {}):
            write(file, json.dumps({"output_path": self.root}).encode())
        self.assertEqual(self.check(self.root), self.root)

    def test_a_damaged_settings_file_does_not_stop_the_other_checks(self):
        for file in dw.settings_files(self.home, "linux", {}):
            write(file, b"not json")
        self.assertEqual(self.check(self.root), self.root)

    @unittest.skipIf(os.name == "nt", "making shortcuts needs special rights on Windows")
    def test_a_shortcut_to_the_home_folder(self):
        link = os.path.join(self.temp, "link")
        os.symlink(self.home, link)
        self.refused(link, "home folder")

    def test_untouched_copies_may_not_go_inside_the_download_folder(self):
        for parent in (self.root, os.path.join(self.root, "keep", "deeper")):
            with self.assertRaises(dw.Refused):
                dw.make_keep_folder(parent, self.root)
        self.assertEqual(os.listdir(self.root), [])

    def test_each_run_gets_its_own_copy_folder(self):
        first = dw.make_keep_folder(self.keep_parent, self.root, "now")
        second = dw.make_keep_folder(self.keep_parent, self.root, "now")
        self.assertNotEqual(first, second)

    def test_the_command_refuses_and_changes_nothing(self):
        write(os.path.join(self.root, "song.m4a"), fake_mp4())
        errors = io.StringIO()
        with contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO()):
            code = dw.main([self.root, "--keep-in", self.keep_parent])
        self.assertEqual(code, 2)
        self.assertIn("Nothing was changed", errors.getvalue())
        self.assertFalse(os.path.exists(self.keep_parent))
        self.assertEqual(read(os.path.join(self.root, "song.m4a")), fake_mp4())


class Damage(Base):
    def setUp(self):
        super().setUp()
        self.keep = dw.make_keep_folder(self.keep_parent, self.root)
        self.said = []

    def watcher(self, **kwargs):
        kwargs.setdefault("wait", "none")
        return dw.Watcher(self.root, self.keep, say=self.said.append, **kwargs)

    def song(self, name, **kwargs):
        path = os.path.join(self.root, "Artist", "Album", name)
        write(path, fake_mp4(**kwargs))
        return path

    def run_to_settled(self, watcher):
        watcher.poll(100.0)
        watcher.poll(104.9)
        self.assertEqual(watcher.done, [])
        watcher.poll(105.0)

    def changed(self, path):
        return read(path) != fake_mp4()

    def test_zeros_in_the_middle_with_an_untouched_copy(self):
        path = self.song("01 Song.m4a")
        watcher = self.watcher()
        self.run_to_settled(watcher)
        before, after = fake_mp4(), read(path)
        self.assertEqual(len(after), len(before))
        different = [i for i in range(len(before)) if before[i] != after[i]]
        self.assertGreater(different[0], len(before) // 3)
        self.assertEqual(after[different[0]:different[-1] + 1], bytes(dw.ZEROS))
        self.assertEqual(read(watcher.done[0][2]), before)
        self.assertEqual(read(os.path.join(self.keep, "Artist", "Album", "01 Song.m4a")), before)
        self.assertTrue(any("DAMAGED" in line and "01 Song.m4a" in line for line in self.said))
        self.assertIn("01 Song.m4a", read(os.path.join(self.keep, "what-was-damaged.txt")).decode())

    def test_cut_to_two_thirds(self):
        path = self.song("01 Song.m4a")
        self.run_to_settled(self.watcher(kind="cut"))
        self.assertEqual(read(path), fake_mp4()[:len(fake_mp4()) * 2 // 3])

    def test_a_few_bytes_changed(self):
        path = self.song("01 Song.m4a")
        self.run_to_settled(self.watcher(kind="bytes"))
        different = sum(a != b for a, b in zip(fake_mp4(), read(path)))
        self.assertEqual(different, 16)

    def test_a_file_still_growing_is_left_until_it_stops(self):
        path = self.song("01 Song.m4a", data=300_000)
        watcher = self.watcher()
        watcher.poll(100.0)
        write(path, fake_mp4())
        watcher.poll(106.0)
        self.assertEqual(watcher.done, [])
        watcher.poll(111.0)
        self.assertEqual(len(watcher.done), 1)

    def test_one_file_only_and_never_the_same_one_twice(self):
        paths = [self.song("0%d Song.m4a" % n) for n in (1, 2, 3)]
        watcher = self.watcher()
        self.run_to_settled(watcher)
        self.assertEqual(sum(self.changed(p) for p in paths), 1)
        self.assertFalse(self.changed(paths[0]), "the first song is left until last")
        for later in (200.0, 300.0):
            watcher.poll(later)
        self.assertEqual(sum(self.changed(p) for p in paths), 1)

    def test_a_replaced_or_renamed_file_is_not_damaged_again(self):
        path = self.song("02 Song.m4a")
        watcher = self.watcher(count=3)
        self.run_to_settled(watcher)
        os.remove(path)
        renamed = self.song("02 Song [Explicit].m4a")  # as a repair or rename would
        watcher.poll(200.0)
        watcher.poll(210.0)
        self.assertFalse(self.changed(renamed))
        self.assertEqual(len(watcher.done), 1)

    def test_several_files_cover_different_kinds_first(self):
        for name in ("01 A.m4a", "02 B.m4a", "03 C [Lossless].m4a", "Video.mp4"):
            self.song(name)
        watcher = self.watcher(count=3)
        self.run_to_settled(watcher)
        self.assertEqual(len({dw.label_of(d[0]) for d in watcher.done}), 3)

    def test_working_folders_temporary_names_and_other_files_are_never_touched(self):
        skipped = []
        for parts in ((".MeedyaDL_temp.nosync", "01 A.m4a"), (".MeedyaDL_held.nosync", "01 A.m4a"),
                      ("Album", ".meedya-copy-01 A.m4a"), ("Album", "cover.jpg")):
            path = os.path.join(self.root, *parts)
            write(path, fake_mp4())
            skipped.append(path)
        self.run_to_settled(self.watcher(count=9))
        self.assertFalse(any(self.changed(p) for p in skipped))

    def test_waits_for_the_extra_formats_in_that_folder(self):
        first = self.song("01 Song [Dolby Atmos].m4a")
        second = self.song("02 Song [Dolby Atmos].m4a")
        watcher = self.watcher(wait="extra-copies")
        self.run_to_settled(watcher)
        watcher.poll(500.0)
        self.assertEqual(watcher.done, [])
        copy = self.song("01 Song.m4a")
        watcher.poll(501.0)
        self.assertEqual([d[0] for d in watcher.done], [second])
        self.assertFalse(self.changed(first) or self.changed(copy))

    def test_only_names_containing_the_text(self):
        self.song("01 A.m4a")
        wanted = self.song("02 B [Lossless].m4a")
        self.song("03 C.m4a")
        watcher = self.watcher(count=3, only="[lossless]")
        self.run_to_settled(watcher)
        self.assertEqual([d[0] for d in watcher.done], [wanted])

    def test_short_or_unreadable_files_are_left_alone(self):
        short = self.song("01 Short.m4a", seconds=12)
        junk = os.path.join(self.root, "02 Junk.m4a")
        write(junk, b"not a music file" * 20000)
        small = self.song("03 Small.m4a", data=1000)
        before = [read(p) for p in (short, junk, small)]
        watcher = self.watcher(count=3)
        self.run_to_settled(watcher)
        self.assertEqual([read(p) for p in (short, junk, small)], before)
        self.assertEqual(watcher.done, [])
        self.assertEqual(sum("Left alone" in line for line in self.said), 3)

    @unittest.skipIf(os.name == "nt", "making shortcuts needs special rights on Windows")
    def test_shortcuts_leading_outside_are_not_followed(self):
        outside = os.path.join(self.temp, "mine", "01 Mine.m4a")
        write(outside, fake_mp4())
        os.symlink(outside, os.path.join(self.root, "01 Link.m4a"))
        os.symlink(os.path.dirname(outside), os.path.join(self.root, "Linked folder"))
        self.run_to_settled(self.watcher(count=5))
        self.assertFalse(self.changed(outside))

    def test_a_part_written_copy_is_removed_and_retries_stop(self):
        path = self.song("01 Song.m4a")
        watcher = self.watcher()
        real_open = open

        def failing(file, mode="r", *a, **k):
            if "x" in mode:
                handle = real_open(file, mode, *a, **k)
                handle.write(b"part")
                handle.flush()
                raise OSError("the drive is full")
            return real_open(file, mode, *a, **k)

        with mock.patch("builtins.open", failing):
            for step in range(2 * dw.MAX_FAILURES + 2):
                watcher.poll(100.0 + step * 10)
        self.assertEqual(watcher.done, [])
        self.assertFalse(self.changed(path))
        left = [n for _, _, names in os.walk(self.keep) for n in names if n != dw.KEEP_MARKER]
        self.assertEqual(left, [])
        self.assertIn(path, watcher.never)
        self.assertTrue(any("could not be copied" in line for line in self.said))

    def test_untouched_copies_are_never_damaged_by_another_run(self):
        write(os.path.join(self.keep, "Artist", "01 Saved.m4a"), fake_mp4())
        # A second run may not watch a folder that holds, or is inside, copies.
        for folder in (self.keep, os.path.join(self.keep, "Artist")):
            with self.assertRaises(dw.Refused):
                self.check(folder)
        # And a watcher over a folder that holds a copy folder skips it.
        outer = dw.Watcher(os.path.dirname(self.keep), self.keep, wait="none", say=self.said.append)
        self.assertEqual(list(dw.media_files(os.path.dirname(self.keep))), [])
        self.assertEqual(outer.done, [])

    def test_a_file_with_a_second_name_elsewhere_is_left_alone(self):
        outside = os.path.join(self.temp, "mine.m4a")
        write(outside, fake_mp4())
        try:
            os.link(outside, os.path.join(self.root, "01 Linked.m4a"))
        except OSError:
            self.skipTest("this drive cannot give a file a second name")
        self.run_to_settled(self.watcher())
        self.assertFalse(self.changed(outside))

    def test_nothing_is_damaged_when_no_copy_can_be_saved(self):
        path = self.song("01 Song.m4a")
        watcher = self.watcher()
        with mock.patch.object(dw, "keep_copy", side_effect=OSError("disk full")):
            self.run_to_settled(watcher)
        self.assertFalse(self.changed(path))
        self.assertEqual(watcher.done, [])

    def test_a_file_that_changes_during_the_copy_is_not_damaged(self):
        path = self.song("01 Song.m4a")
        real = dw.keep_copy

        def copy_then_change(*args):
            result = real(*args)
            write(path, fake_mp4(data=700_000))
            return result

        watcher = self.watcher()
        with mock.patch.object(dw, "keep_copy", side_effect=copy_then_change):
            self.run_to_settled(watcher)
        self.assertEqual(read(path), fake_mp4(data=700_000))
        self.assertEqual(watcher.done, [])

    def test_a_write_that_fails_names_the_untouched_copy(self):
        path = self.song("01 Song.m4a")
        watcher = self.watcher()
        real = os.fsync
        calls = []

        def fail_second(handle):  # the first call saves the copy
            calls.append(handle)
            if len(calls) > 1:
                raise OSError("drive removed")
            real(handle)

        with mock.patch.object(dw.os, "fsync", side_effect=fail_second):
            self.run_to_settled(watcher)
        said = "\n".join(self.said)
        self.assertIn("partly changed", said)
        self.assertIn(os.path.join(self.keep, "Artist", "Album", "01 Song.m4a"), said)
        self.assertEqual(read(os.path.join(self.keep, "Artist", "Album", "01 Song.m4a")), fake_mp4())
        self.assertTrue(self.changed(path))

    def test_an_earlier_untouched_copy_is_never_overwritten(self):
        path = self.song("01 Song.m4a")
        first, _ = dw.keep_copy(path, "01 Song.m4a", self.keep)
        write(path, b"later")
        second, _ = dw.keep_copy(path, "01 Song.m4a", self.keep)
        self.assertNotEqual(first, second)
        self.assertEqual(read(first), fake_mp4())


if __name__ == "__main__":
    unittest.main(verbosity=2)
