#!/usr/bin/env bash
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License. See LICENSE file in the project root.
#
# Self-test for scripts/release/updater-manifest.sh (#1504).
#
# Uses a fake `gh` on PATH that treats a local folder as the release, so no
# network or token is needed. Checks that the Arch package key is added
# without losing any key already published, that a package with no signature
# gets no key, and that `verify` expects the key only when the signature is on
# the release.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/updater-manifest.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/bin"

# The fake `gh`: "release" = the folder named by FAKE_RELEASE.
cat > "$TMP/bin/gh" <<'GH'
#!/usr/bin/env bash
set -u
sub="$1 $2"; shift 2
case "$sub" in
  "release download")
    pattern=""; dir=""
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --pattern) pattern="$2"; shift ;;
        --dir) dir="$2"; shift ;;
      esac
      shift
    done
    [ -f "$FAKE_RELEASE/$pattern" ] || exit 1
    mkdir -p "$dir"; cp "$FAKE_RELEASE/$pattern" "$dir/$pattern" ;;
  "release view") ls "$FAKE_RELEASE" ;;
  "release upload")
    shift # the tag
    for f in "$@"; do
      case "$f" in --*) ;; *) [ -f "$f" ] && cp "$f" "$FAKE_RELEASE/" ;; esac
    done ;;
  *) exit 1 ;;
esac
GH
chmod +x "$TMP/bin/gh"

export PATH="$TMP/bin:$PATH"
export REPO="owner/repo"
fails=0
check() { # description, command...
  local d="$1"; shift
  if "$@"; then echo "ok   - $d"; else echo "FAIL - $d"; fails=$((fails + 1)); fi
}

V="1.13.0-alpha.1"; TAG="v$V"
new_release() { # fresh release folder with a deb + its signature
  export FAKE_RELEASE="$TMP/rel-$1"
  export UPDATER_WORKDIR="$TMP/work-$1" UPDATER_VERIFY_DIR="$TMP/verify-$1"
  mkdir -p "$FAKE_RELEASE"
  echo "debsig" > "$FAKE_RELEASE/MeedyaDL_${V}_amd64.deb.sig"
  echo "deb" > "$FAKE_RELEASE/MeedyaDL_${V}_amd64.deb"
}
keys() { jq -r '.platforms | keys | join(" ")' "$FAKE_RELEASE/latest.json"; }
has_key() { jq -e --arg k "$1" '.platforms | has($k)' "$FAKE_RELEASE/latest.json" >/dev/null; }

# 1. Ten keys already published + the package signature -> eleven, none lost.
new_release one
published='{"version":"'$V'","notes":"n","pub_date":"d","platforms":{'
for k in darwin-aarch64 windows-x86_64 windows-x86_64-nsis windows-aarch64 windows-aarch64-nsis linux-x86_64 linux-x86_64-deb linux-x86_64-rpm linux-aarch64-deb linux-aarch64-rpm; do
  published+='"'$k'":{"signature":"s","url":"u"},'
done
published="${published%,}}}"
echo "$published" > "$FAKE_RELEASE/latest.json"
echo "pkgsig" > "$FAKE_RELEASE/MeedyaDL_${V}_x86_64.pkg.tar.zst.sig"
echo "pkg" > "$FAKE_RELEASE/MeedyaDL_${V}_x86_64.pkg.tar.zst"
bash "$SCRIPT" build "$TAG" >/dev/null 2>&1
check "build exits cleanly" test -f "$FAKE_RELEASE/latest.json"
check "11 keys after adding the package" test "$(jq '.platforms|length' "$FAKE_RELEASE/latest.json")" = 11
check "the package key is there" has_key linux-x86_64-pacman
check "no earlier key was lost" has_key linux-aarch64-rpm
check "the package key points at the package" \
  test "$(jq -r '.platforms["linux-x86_64-pacman"].url' "$FAKE_RELEASE/latest.json")" = \
  "https://github.com/owner/repo/releases/download/$TAG/MeedyaDL_${V}_x86_64.pkg.tar.zst"
check "verify (strict) passes" bash "$SCRIPT" verify "$TAG" strict

# 2. Package without a signature -> warning, no key, run passes.
new_release two
echo "pkg" > "$FAKE_RELEASE/MeedyaDL_${V}_x86_64.pkg.tar.zst"
out="$(bash "$SCRIPT" build "$TAG" 2>&1)"; rc=$?
check "unsigned package: run passes" test "$rc" = 0
check "unsigned package: warning printed" grep -q "with no matching .sig" <<<"$out"
check "unsigned package: no pacman key" bash -c '! jq -e ".platforms|has(\"linux-x86_64-pacman\")" "$0" >/dev/null' "$FAKE_RELEASE/latest.json"
check "unsigned package: the deb key is still there" has_key linux-x86_64-deb

# 3. Verify on a release with no package expects no pacman key.
check "verify (strict) with no package passes" bash "$SCRIPT" verify "$TAG" strict

# 4. Signature present but key missing from the live manifest -> reported.
new_release three
echo "pkgsig" > "$FAKE_RELEASE/MeedyaDL_${V}_x86_64.pkg.tar.zst.sig"
echo '{"version":"'$V'","platforms":{"linux-x86_64-deb":{"signature":"s","url":"u"}}}' > "$FAKE_RELEASE/latest.json"
check "verify (strict) reports a missing pacman key" bash -c '! bash "$0" verify "$1" strict >/dev/null 2>&1' "$SCRIPT" "$TAG"
out="$(bash "$SCRIPT" verify "$TAG" strict 2>&1 || true)"
check "the report names the pacman key" grep -q "linux-x86_64-pacman" <<<"$out"

if [ "$fails" -ne 0 ]; then echo "$fails check(s) failed"; exit 1; fi
echo "All updater-manifest checks passed"
