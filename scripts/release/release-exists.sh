#!/usr/bin/env bash
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
#
# scripts/release/release-exists.sh
# =================================
#
# Says whether a GitHub Release exists for a tag, and tells "there is no
# release" apart from "GitHub could not be asked".
#
# USAGE:
#   scripts/release/release-exists.sh <TAG> <REPO>
#
# EXIT CODES:
#   0  a release for the tag exists (published or draft).
#   3  there is no release: the repository's release list was read in full
#      and the tag is not on it.
#   1  every attempt failed, so nobody knows. The caller must not create or
#      change a release on the strength of this.
#   2  called wrongly (missing arguments).
#   Any other code means the script itself broke; treat it like 1.
#
# WHY A FAILED `gh release view` IS NOT ENOUGH
# --------------------------------------------
# release.yml used to take any failure of `gh release view` -- a timeout, a
# rate limit, a GitHub fault -- to mean "no release yet", and went on to
# create one. Its "release not found" message is not trusted either, because
# it can follow a server error. The single-release address
# (`releases/tags/<tag>`) answers "not found" for a draft, so it cannot show
# absence. A successful read of the whole list can: with a token that may
# write to the repository, the list includes drafts.

set -uo pipefail

if [ "$#" -ne 2 ] || [ -z "$1" ] || [ -z "$2" ]; then
  echo "usage: $0 <TAG> <REPO>" >&2
  exit 2
fi

tag="$1"
repo="$2"

for attempt in 1 2 3; do
  if gh release view "$tag" --repo "$repo" >/dev/null 2>&1; then
    exit 0
  fi
  if tags=$(gh api --paginate "repos/$repo/releases?per_page=100" --jq '.[].tag_name'); then
    if grep -qxF -- "$tag" <<<"$tags"; then
      exit 0
    fi
    exit 3
  fi
  echo "::warning::Could not find out whether a release exists for $tag (attempt $attempt of 3)" >&2
  if [ "$attempt" -lt 3 ]; then
    sleep 2
  fi
done

exit 1
