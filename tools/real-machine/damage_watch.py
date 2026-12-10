#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
"""Damage newly downloaded files on purpose, to test MeedyaDL's checking and
repair on a real computer (issue #1521, used by the checklist in #1522).

Plain use: make a NEW, EMPTY folder, set it as MeedyaDL's download folder,
start this script on that folder, then start the download.

    python3 damage_watch.py "/full/path/to/new-empty-folder"      (Mac, Linux)
    py damage_watch.py "D:\\damage-test-1"                        (Windows)

By default it damages one file, with zeros in the middle, once MeedyaDL has
started on the extra formats (some song exists as two files in one folder).
Before damaging a file it saves an untouched copy in another folder, and it
never deletes that copy.

Only the Python standard library is used. Python 3.8 or newer.
"""

import argparse
import hashlib
import json
import os
import re
import stat
import struct
import sys
import time

MEDIA = (".m4a", ".mp4", ".m4v")
# Files a computer puts into a folder by itself; they do not make it "not empty".
CLUTTER = (".ds_store", "thumbs.db", "desktop.ini")
ZEROS = 64 * 1024
MIN_SECONDS = 30.0
CHUNK = 1024 * 1024
IDENTIFIERS = ("com.meedyasuite.meedyadl", "io.github.meedyadl")
KEEP_PARENT = "MeedyaDL damage originals"
# Put in every folder of untouched copies, so that no run (this one or another
# one watching a folder that holds it) ever damages the copies (#1525).
KEEP_MARKER = ".damage-originals"
MAX_FAILURES = 3  # a file whose untouched copy cannot be saved is left alone after this many tries


class Refused(Exception):
    """The script will not work in this folder."""


class TryLater(Exception):
    """The file changed or was busy; nothing was done to it."""


class Unsuitable(Exception):
    """This file will never be damaged; the message says why."""


# ------------------------------------------------------------------
# Folders that are refused
# ------------------------------------------------------------------

def same_folder(a, b):
    try:
        return os.path.samefile(a, b)
    except OSError:
        return os.path.normcase(os.path.realpath(a)) == os.path.normcase(os.path.realpath(b))


def with_parents(path):
    path = os.path.realpath(path)
    while True:
        yield path
        parent = os.path.dirname(path)
        if parent == path:
            return
        path = parent


def is_inside(path, folder):
    """Whether `path` is `folder` or somewhere under it."""
    return any(same_folder(p, folder) for p in with_parents(path))


def real_entries(folder):
    return [n for n in os.listdir(folder) if n.lower() not in CLUTTER]


def music_folder(home, platform, env):
    """The computer's Music folder, as MeedyaDL would find it."""
    if platform == "win32":
        try:
            import winreg

            key = winreg.OpenKey(
                winreg.HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
            )
            value, _ = winreg.QueryValueEx(key, "My Music")
            return os.path.expandvars(value)
        except (ImportError, OSError):
            pass
    elif platform != "darwin":
        config = env.get("XDG_CONFIG_HOME") or os.path.join(home, ".config")
        try:
            with open(os.path.join(config, "user-dirs.dirs"), encoding="utf-8") as f:
                for line in f:
                    found = re.match(r'\s*XDG_MUSIC_DIR="(.*)"', line)
                    if found:
                        return found.group(1).replace("$HOME", home)
        except OSError:
            pass
    return os.path.join(home, "Music")


def settings_files(home, platform, env):
    if platform == "darwin":
        base = os.path.join(home, "Library", "Application Support")
    elif platform == "win32":
        base = env.get("APPDATA") or os.path.join(home, "AppData", "Roaming")
    else:
        base = env.get("XDG_DATA_HOME") or os.path.join(home, ".local", "share")
    return [os.path.join(base, name, "settings.json") for name in IDENTIFIERS]


def app_download_folders(home, platform, env):
    """(what it is, folder) for MeedyaDL's default and chosen download folders."""
    found = [
        ("MeedyaDL's default download folder",
         os.path.join(music_folder(home, platform, env), "Apple Music")),
        ("MeedyaDL's default download folder", os.path.join(home, "Music", "Apple Music")),
    ]
    for file in settings_files(home, platform, env):
        try:
            with open(file, encoding="utf-8") as f:
                chosen = json.load(f).get("output_path")
        except (OSError, ValueError, AttributeError):
            continue
        if isinstance(chosen, str) and chosen.strip():
            found.append(("the download folder chosen in MeedyaDL", os.path.expanduser(chosen)))
    return found


def check_folder(folder, home=None, platform=None, env=None, is_mount=os.path.ismount):
    """The real path of `folder`, or `Refused` saying why not."""
    home = home or os.path.expanduser("~")
    platform = platform or sys.platform
    env = os.environ if env is None else env
    if not folder or not folder.strip():
        raise Refused("No folder was named.")
    if not os.path.isdir(folder):
        raise Refused("That is not a folder that exists. Make a new, empty folder first.")
    real = os.path.realpath(folder)
    if os.path.dirname(real) == real or is_mount(real):
        raise Refused("That is the top of a drive. Make a new, empty folder on it and name that.")
    if any(os.path.exists(os.path.join(p, KEEP_MARKER)) for p in with_parents(real)):
        raise Refused("That folder holds untouched copies saved by this script. Name another folder.")
    if any(same_folder(real, p) for p in with_parents(home)):
        raise Refused("That is your home folder, or a folder that contains it.")
    for what, other in app_download_folders(home, platform, env):
        if os.path.isdir(other) and same_folder(real, other) and real_entries(real):
            raise Refused(
                "That is %s and it holds files. Make a new, empty folder, and set it as "
                "MeedyaDL's download folder for this test." % what
            )
    try:
        entries = real_entries(real)
    except OSError as e:
        raise Refused("That folder cannot be read: %s" % e)
    if entries:
        raise Refused(
            "That folder is not empty (it holds, for example, \"%s\"). Make a new, empty "
            "folder." % sorted(entries)[0]
        )
    return real


def make_keep_folder(parent, watched, stamp=None):
    """A new folder for the untouched copies, outside the watched folder."""
    if is_inside(os.path.abspath(parent), watched):
        raise Refused("The folder for untouched copies must be outside the download folder.")
    os.makedirs(parent, exist_ok=True)
    stamp = stamp or time.strftime("%Y-%m-%d_%Hh%Mm%Ss")
    for number in range(1, 1000):
        name = stamp if number == 1 else "%s_%d" % (stamp, number)
        path = os.path.join(parent, name)
        try:
            os.mkdir(path)
            with open(os.path.join(path, KEEP_MARKER), "w", encoding="utf-8") as marker:
                marker.write("Untouched copies made by damage_watch.py. Never damage anything here.\n")
            return path
        except FileExistsError:
            continue
    raise Refused("A new folder for untouched copies could not be made.")


# ------------------------------------------------------------------
# Reading the shape of an MP4 file
# ------------------------------------------------------------------

def boxes(f, start, end):
    """(kind, start of contents, end of box) for each box between the two."""
    at = start
    while at + 8 <= end:
        f.seek(at)
        head = f.read(8)
        if len(head) < 8:
            return
        size, kind = struct.unpack(">I4s", head)
        contents = at + 8
        if size == 1:
            wide = f.read(8)
            if len(wide) < 8:
                return
            size = struct.unpack(">Q", wide)[0]
            contents = at + 16
        elif size == 0:
            size = end - at
        if size < contents - at or at + size > end:
            return
        yield kind, contents, at + size
        at += size


def shape(f, length):
    """(length in seconds or None, [(start, end) of each block of sound and picture])."""
    seconds = None
    data = []
    for kind, start, end in list(boxes(f, 0, length)):
        if kind == b"mdat":
            data.append((start, end))
        elif kind == b"moov":
            for inner, inner_start, inner_end in list(boxes(f, start, end)):
                if inner != b"mvhd":
                    continue
                f.seek(inner_start)
                body = f.read(min(32, inner_end - inner_start))
                if len(body) >= 32 and body[0] == 1:
                    scale, ticks = struct.unpack(">IQ", body[20:32])
                elif len(body) >= 20 and body[0] == 0:
                    scale, ticks = struct.unpack(">II", body[12:20])
                else:
                    continue
                if scale and ticks:
                    seconds = ticks / scale
    return seconds, data


def middle_of_data(data):
    """(position, end of its block): halfway through the sound and picture data,
    moved back if needed so that a full run of zeros fits."""
    usable = [(a, b) for a, b in data if b - a >= 2 * ZEROS]
    if not usable:
        raise Unsuitable("it holds too little sound to damage safely past the start")
    half = sum(b - a for a, b in usable) // 2
    for start, end in usable:
        if half < end - start:
            return min(start + half, end - ZEROS), end
        half -= end - start
    start, end = usable[-1]
    return end - ZEROS, end


def plan(path, kind):
    """What to do to the file: (position, number of bytes, plain description)."""
    length = os.path.getsize(path)
    with open(path, "rb") as f:
        seconds, data = shape(f, length)
    if seconds is None:
        raise Unsuitable("its playing time cannot be read")
    if seconds < MIN_SECONDS:
        raise Unsuitable("it plays for under %d seconds" % MIN_SECONDS)
    position, _ = middle_of_data(data)
    where = "about halfway through (it plays for %d seconds)" % seconds
    if kind == "zeros":
        return position, ZEROS, "wrote %d KB of zeros %s" % (ZEROS // 1024, where)
    if kind == "bytes":
        return position, 16, "changed 16 bytes %s" % where
    keep = length * 2 // 3
    return keep, length - keep, "cut it to two-thirds of its length (%d of %d bytes)" % (keep, length)


# ------------------------------------------------------------------
# Damaging one file
# ------------------------------------------------------------------

def state(info):
    return (info.st_size, info.st_mtime_ns, info.st_dev, info.st_ino)


def digest(f):
    f.seek(0)
    h = hashlib.sha256()
    for block in iter(lambda: f.read(CHUNK), b""):
        h.update(block)
    return h.hexdigest()


def keep_copy(path, relative, keep_folder):
    """Saves an untouched copy; returns (copy path, fingerprint). Never overwrites."""
    target = os.path.join(keep_folder, relative)
    os.makedirs(os.path.dirname(target), exist_ok=True)
    stem, extension = os.path.splitext(target)
    number = 1
    while os.path.lexists(target):
        number += 1
        target = "%s (%d)%s" % (stem, number, extension)
    h = hashlib.sha256()
    try:
        with open(path, "rb") as source, open(target, "xb") as copy:
            for block in iter(lambda: source.read(CHUNK), b""):
                h.update(block)
                copy.write(block)
            copy.flush()
            os.fsync(copy.fileno())
        with open(target, "rb") as copy:
            if digest(copy) != h.hexdigest():
                raise OSError("the untouched copy does not match the file")
    except OSError:
        # Remove the part-written copy this call made (and only this one), so
        # a drive that is full does not fill up with them (#1525).
        try:
            os.remove(target)
        except OSError:
            pass
        raise
    return target, h.hexdigest()


def damage(root, path, kind, keep_folder):
    """Copies the file, then damages it. Returns (description, copy path)."""
    before = os.lstat(path)
    if not stat.S_ISREG(before.st_mode):
        raise Unsuitable("it is not an ordinary file")
    if before.st_nlink > 1:
        raise Unsuitable("it has a second name somewhere else (a hard link)")
    if not is_inside(path, root):
        raise Unsuitable("it leads outside the folder")
    position, count, description = plan(path, kind)
    copy, fingerprint = keep_copy(path, os.path.relpath(path, root), keep_folder)
    flags = os.O_RDWR | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
    with os.fdopen(os.open(path, flags), "r+b") as f:
        # Nothing may have changed it between the copy and now.
        now = os.fstat(f.fileno())
        if (now.st_size != before.st_size or state(os.lstat(path)) != state(before)
                or digest(f) != fingerprint):
            raise TryLater("it changed while its copy was being made")
        try:
            if kind == "cut":
                f.truncate(position)
            else:
                f.seek(position)
                if kind == "zeros":
                    new = bytes(count)
                    if f.read(count) == new:
                        raise Unsuitable("that part of it is already all zeros")
                    f.seek(position)
                    f.write(new)
                else:
                    for step in range(count):
                        f.seek(position + step * 256)
                        old = f.read(1)
                        f.seek(position + step * 256)
                        f.write(bytes([old[0] ^ 0xFF]))
            f.flush()
            os.fsync(f.fileno())
        except OSError as e:
            raise Unsuitable(
                "writing the damage failed part-way (%s); the file may be partly changed, "
                "and its untouched copy is at %s" % (e, copy))
    return description, copy


# ------------------------------------------------------------------
# Watching the folder
# ------------------------------------------------------------------

def song_name(path):
    """The file's name without its ending and without labels such as [Lossless]."""
    stem = os.path.splitext(os.path.basename(path))[0]
    while True:
        shorter = re.sub(r"\s*\[[^\[\]]*\]\s*$", "", stem)
        if shorter == stem or not shorter:
            return stem.lower()
        stem = shorter


def label_of(path):
    name = os.path.basename(path)
    return (tuple(re.findall(r"\[[^\[\]]*\]", name)), os.path.splitext(name)[1].lower())


def media_files(root):
    """Music and video files under `root`, leaving out anything whose name (or
    folder) starts with a dot, and anything reached through a shortcut."""
    for folder, folders, files in os.walk(root):
        if os.path.exists(os.path.join(folder, KEEP_MARKER)):
            folders[:] = []
            continue
        folders[:] = [
            d for d in folders
            if not d.startswith(".")
            and not os.path.islink(os.path.join(folder, d))
            and is_inside(os.path.join(folder, d), root)
        ]
        for name in files:
            path = os.path.join(folder, name)
            if name.startswith(".") or not name.lower().endswith(MEDIA):
                continue
            if os.path.islink(path):
                continue
            yield path


class Watcher:
    def __init__(self, root, keep_folder, count=1, kind="zeros", settle=5.0,
                 wait="extra-copies", only="", say=print):
        self.root = root
        self.keep_folder = keep_folder
        self.count = count
        self.kind = kind
        self.settle = settle
        self.wait = wait
        self.only = only.lower()
        self.say = say
        self.seen = {}  # path -> (state, time it last changed, order first seen)
        self.never = set()  # paths not to be looked at again
        self.failures = {}  # path -> times its untouched copy could not be saved
        self.songs = set()  # song names already damaged
        self.labels = set()  # kinds of file already damaged
        self.done = []  # (path, description, copy)
        self.polls = 0

    def poll(self, now):
        """Looks at the folder once and damages what is ready."""
        self.polls += 1
        present = {}
        for path in media_files(self.root):
            try:
                current = state(os.lstat(path))
            except OSError:
                continue
            previous = self.seen.get(path)
            if previous is None:
                self.say("New file: %s" % os.path.relpath(path, self.root))
                present[path] = (current, now, self.polls)
            elif previous[0] != current:
                present[path] = (current, now, previous[2])
            else:
                present[path] = previous
        self.seen = present

        names = {}
        for path in present:
            key = (os.path.dirname(path), song_name(path))
            names[key] = names.get(key, 0) + 1
        started = {folder for (folder, _), n in names.items() if n > 1}

        ready = [
            path for path, (current, since, _) in present.items()
            if path not in self.never
            and current[0] > 0
            and now - since >= self.settle
            and song_name(path) not in self.songs
            and self.only in os.path.basename(path).lower()
            and (self.wait == "none" or os.path.dirname(path) in started)
        ]
        # A kind of file not damaged yet comes first; then the files that came
        # first (the main download), leaving the very first song until last.
        ready.sort(key=lambda p: (present[p][2], p))
        ready = ready[1:] + ready[:1]
        while ready and len(self.done) < self.count:
            ready.sort(key=lambda p: label_of(p) in self.labels)
            path = ready.pop(0)
            if song_name(path) in self.songs:
                continue
            self.try_damage(path)

    def try_damage(self, path):
        shown = os.path.relpath(path, self.root)
        try:
            description, copy = damage(self.root, path, self.kind, self.keep_folder)
        except Unsuitable as why:
            self.never.add(path)
            self.say("Left alone: %s, because %s." % (shown, why))
            return
        except (TryLater, OSError) as why:
            if isinstance(why, OSError):
                self.failures[path] = self.failures.get(path, 0) + 1
                if self.failures[path] >= MAX_FAILURES:
                    self.never.add(path)
                    self.say("Left alone: %s, because it could not be copied %d times (%s). "
                             "Is the drive full?" % (shown, MAX_FAILURES, why))
                    return
            self.say("Not yet: %s (%s). Will try again." % (shown, why))
            self.seen.pop(path, None)
            return
        self.never.add(path)
        self.songs.add(song_name(path))
        self.labels.add(label_of(path))
        self.done.append((path, description, copy))
        line = "DAMAGED: %s\n  What: %s\n  Untouched copy: %s" % (shown, description, copy)
        self.say("\a" + line)
        with open(os.path.join(self.keep_folder, "what-was-damaged.txt"), "a",
                  encoding="utf-8") as log:
            log.write("%s  %s\n" % (time.strftime("%Y-%m-%d %H:%M:%S"), line))

    def finished(self):
        return len(self.done) >= self.count


def main(argv=None):
    for stream in (sys.stdout, sys.stderr):
        try:  # A Windows window may not be able to show every character.
            stream.reconfigure(errors="backslashreplace", line_buffering=True)
        except AttributeError:
            pass
    parser = argparse.ArgumentParser(
        description="Damage newly downloaded files on purpose, to test MeedyaDL's repair.")
    parser.add_argument("folder", help="a NEW, EMPTY folder, set as MeedyaDL's download folder")
    parser.add_argument("--kind", choices=("zeros", "cut", "bytes"), default="zeros",
                        help="zeros in the middle (default), cut to two-thirds, or a few "
                             "bytes changed (which a check may not notice)")
    parser.add_argument("--count", type=int, default=1, help="how many songs to damage (default 1)")
    parser.add_argument("--wait", choices=("extra-copies", "none"), default="extra-copies",
                        help="extra-copies (default): wait until a song exists as two files, so "
                             "the main download has finished; none: do not wait (use when no "
                             "extra formats are downloaded)")
    parser.add_argument("--only", default="", help="only files whose name contains this text")
    parser.add_argument("--settle", type=float, default=5.0,
                        help="seconds a file must stay unchanged first (default 5)")
    parser.add_argument("--keep-in", default=os.path.join(os.path.expanduser("~"), KEEP_PARENT),
                        help="where untouched copies are saved (default: \"%s\" in your home "
                             "folder)" % KEEP_PARENT)
    parser.add_argument("--minutes", type=float, default=0,
                        help="give up after this long (default: keep waiting)")
    args = parser.parse_args(argv)
    if args.count < 1:
        parser.error("--count must be 1 or more")
    if args.settle < 1:
        parser.error("--settle must be 1 or more")
    try:
        root = check_folder(args.folder)
        keep = make_keep_folder(args.keep_in, root)
    except (Refused, OSError) as why:
        print("Refused: %s\nNothing was changed." % why, file=sys.stderr)
        return 2
    print("Watching: %s" % root)
    print("Untouched copies will be saved in: %s" % keep)
    print("It will damage %d file(s) (%s). Do not put files of your own in the folder." %
          (args.count, args.kind))
    print("Start the download in MeedyaDL now. Press Ctrl+C to stop.")
    watcher = Watcher(root, keep, args.count, args.kind, args.settle, args.wait, args.only)
    end = time.monotonic() + args.minutes * 60 if args.minutes > 0 else None
    try:
        while not watcher.finished() and (end is None or time.monotonic() < end):
            watcher.poll(time.monotonic())
            if not watcher.finished():
                time.sleep(1)
    except KeyboardInterrupt:
        print("\nStopped.")
    print("Damaged %d of %d file(s). Untouched copies are in: %s" %
          (len(watcher.done), args.count, keep))
    return 0 if watcher.finished() else 1


if __name__ == "__main__":
    sys.exit(main())
