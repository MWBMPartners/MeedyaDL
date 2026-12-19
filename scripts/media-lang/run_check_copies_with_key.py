#!/usr/bin/env python3
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License (see LICENSE).
"""
run_check_copies_with_key.py: runs check_copies.py with a read-only key.

MeedyaSuite-core (MWBM's shared code library, where the master copy of the
language policy lives) is a PRIVATE repository. check_copies.py was written for
a public one: it downloads files from raw.githubusercontent.com with no key and
looks commits up on api.github.com with only an optional key. It is itself an
exact copy of core's master script, so it must NOT be edited here (its
fingerprint is checked). This wrapper therefore leaves it untouched and adds
what it lacks from the outside:

  * every download of a core file from raw.githubusercontent.com is turned into
    GitHub's documented "file contents" request on api.github.com, asking for
    the raw file, and carries the key;
  * every https request to api.github.com carries the key (the default
    GITHUB_TOKEN of a workflow cannot read another private repository, so it is
    replaced). The key is sent to no other host and never over plain http, and
    it is not re-sent if GitHub redirects the request.

Everything else is check_copies.py unchanged: same arguments, same messages,
same exit code. The key is looked for in this order:

  1. MEEDYASUITE_CORE_READ_TOKEN
  2. on a developer machine only (not in GitHub Actions): GITHUB_TOKEN, then
     `gh auth token`

In GitHub Actions only MEEDYASUITE_CORE_READ_TOKEN counts: the workflow's own
GITHUB_TOKEN cannot read core, so falling back to it would only turn a missing
key into a confusing "not found". The key is never printed. With no usable key
in GitHub Actions the wrapper stops with a plain message.

Follow-up: give the master script this ability itself (a pull request in core),
then retire this wrapper at the next `check_copies.py --update`.
"""

import os
import runpy
import shutil
import subprocess
import sys
import urllib.parse
import urllib.request

CORE_REPO = "MWBMPartners/MeedyaSuite-core"
RAW_HOST = "raw.githubusercontent.com"
API_HOST = "api.github.com"


def find_key(env=None, gh_runner=None):
    """Return (key, where_it_came_from) or (None, None). Never prints the key."""
    env = os.environ if env is None else env
    value = env.get("MEEDYASUITE_CORE_READ_TOKEN", "").strip()
    if value:
        return value, "MEEDYASUITE_CORE_READ_TOKEN"
    if env.get("GITHUB_ACTIONS") != "true":
        value = env.get("GITHUB_TOKEN", "").strip()
        if value:
            return value, "GITHUB_TOKEN"
        run = gh_runner or _gh_auth_token
        value = (run() or "").strip()
        if value:
            return value, "gh auth token"
    return None, None


def _gh_auth_token():
    gh = shutil.which("gh")
    if not gh:
        return ""
    try:
        done = subprocess.run([gh, "auth", "token"], capture_output=True, text=True, timeout=20)
    except (OSError, subprocess.SubprocessError):
        return ""
    return done.stdout if done.returncode == 0 else ""


def contents_url(raw_url):
    """Turn .../MWBMPartners/MeedyaSuite-core/<commit>/<path> on the raw host
    into the api.github.com file-contents address for the same file, or return
    None if it is not a core file on the raw host."""
    parts = urllib.parse.urlsplit(raw_url)
    if parts.scheme != "https" or parts.netloc != RAW_HOST:
        return None
    prefix = "/" + CORE_REPO + "/"
    if not parts.path.startswith(prefix):
        return None
    rest = parts.path[len(prefix):]
    commit, _, path = rest.partition("/")
    if not commit or not path:
        return None
    return (f"https://{API_HOST}/repos/{CORE_REPO}/contents/"
            f"{urllib.parse.quote(path, safe='/')}?ref={urllib.parse.quote(commit, safe='')}")


class KeyHandler(urllib.request.BaseHandler):
    """Adds the key, and rewrites raw-host core downloads, on every request."""

    handler_order = 400

    def __init__(self, key):
        self.key = key

    def https_request(self, request):
        new_url = contents_url(request.full_url)
        if new_url is not None:
            request.full_url = new_url
            request.add_header("Accept", "application/vnd.github.raw")
        parts = urllib.parse.urlsplit(request.full_url)
        if parts.scheme == "https" and parts.netloc == API_HOST:
            # Replace, never keep, any other Authorization header: the default
            # workflow token cannot read this private repository.
            request.headers.pop("Authorization", None)
            request.add_unredirected_header("Authorization", f"Bearer {self.key}")
            request.add_unredirected_header("X-GitHub-Api-Version", "2022-11-28")
        return request



def main():
    key, _where = find_key()
    if key is None:
        if os.environ.get("GITHUB_ACTIONS") == "true":
            print("MWBM-MEDIA-LANG copy check FAILED: the read-only key for the private "
                  "core library (MEEDYASUITE_CORE_READ_TOKEN) is missing, so the master "
                  "copies cannot be read. Add it under Settings > Secrets and variables > "
                  "Actions.", file=sys.stderr)
        else:
            print("MWBM-MEDIA-LANG copy check FAILED: no key found to read the private core "
                  "library. Sign in with `gh auth login`, or set MEEDYASUITE_CORE_READ_TOKEN.",
                  file=sys.stderr)
        return 1
    urllib.request.install_opener(urllib.request.build_opener(KeyHandler(key)))
    script = os.path.join(os.path.dirname(os.path.abspath(__file__)), "check_copies.py")
    sys.argv[0] = script
    try:
        runpy.run_path(script, run_name="__main__")
    except SystemExit as done:
        code = done.code
        return code if isinstance(code, int) else (0 if code is None else 1)
    return 0


if __name__ == "__main__":
    sys.exit(main())
