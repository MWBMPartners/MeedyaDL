#!/usr/bin/env bash
# Copyright (c) 2024-2026 MeedyaSuite
# Licensed under the MIT License (see LICENSE).
#
# core_access.sh: lets this runner read the private MeedyaSuite-core library.
#
# MeedyaSuite-core (MWBM's shared code library) is a PRIVATE repository, and
# the Rust build downloads it with git. This script is called, first thing, by
# every job that compiles or inspects the Rust code, through the shared step
# `.github/actions/core-access`. It:
#
#   1. refuses to run on a self-hosted machine (the git setting it writes is
#      only safe on a throwaway GitHub-hosted runner);
#   2. stops with ONE plain message if the read-only key is missing. It never
#      skips: a skipped check would show a green tick for code nobody built;
#   3. hides the key (and the form git sends) from the log;
#   4. asks GitHub whether the key works, so an expired key is reported in
#      plain words before Rust starts, and warns 30 days before it expires;
#   5. tells git to use the key for the core repository ONLY, never for the
#      rest of github.com (so the checkout of this repository, and every other
#      download, is untouched). The setting is written to the runner's own git
#      settings in its home folder, never into the repository, never into
#      Cargo.lock (which stores only the plain address) and never into a cache;
#   6. makes cargo use the ordinary `git` program, which honours that setting.
#
# The key is read from the environment variable CORE_TOKEN only. It is never
# put on a command line, and this script never turns on command tracing.
#
# Local use (a developer machine), for trying the messages:
#   CORE_TOKEN= GIT_CONFIG_GLOBAL="$(mktemp)" bash .github/scripts/core_access.sh
# Setting GIT_CONFIG_GLOBAL keeps your own git settings out of it.

set -euo pipefail

CORE_REPO="MWBMPartners/MeedyaSuite-core"
API_URL="${CORE_ACCESS_API_URL:-https://api.github.com/repos/${CORE_REPO}}"
TOKEN="${CORE_TOKEN:-}"
WARN_DAYS=30

# Where GitHub collects values for later steps. Harmless /dev/null off GitHub.
GITHUB_ENV_FILE="${GITHUB_ENV:-/dev/null}"
GITHUB_OUTPUT_FILE="${GITHUB_OUTPUT:-/dev/null}"

fail() {
  echo "::error title=Cannot read the private core library::$1"
  exit 1
}

# 1. Only on a throwaway GitHub-hosted runner.
if [ -n "${RUNNER_ENVIRONMENT:-}" ] && [ "${RUNNER_ENVIRONMENT}" != "github-hosted" ]; then
  fail "This step only runs on a GitHub-hosted runner. It writes a git setting that would stay on a machine that is used again, so it refuses to run on a self-hosted one."
fi

# 2. No key: stop, with wording that fits who ran it.
if [ -z "${TOKEN}" ]; then
  if [ "${CORE_IS_FORK:-false}" = "true" ]; then
    fail "This check needs access to a private MWBM library, which a pull request from someone else's copy of the repository cannot be given. A maintainer must run it from a branch in this repository."
  elif [ "${GITHUB_ACTOR:-}" = "dependabot[bot]" ]; then
    fail "The read-only key for the private core library is missing from Dependabot's secrets. Add MEEDYASUITE_CORE_READ_TOKEN under Settings > Secrets and variables > Dependabot."
  else
    fail "The read-only key for the private core library is missing. Add MEEDYASUITE_CORE_READ_TOKEN under Settings > Secrets and variables > Actions (see DEV_NOTES.md, 'Building with the private core library')."
  fi
fi

# 3. Hide the key, and the form git sends (base64 of "x-access-token:<key>"),
#    from the log. Never `set -x` and never GIT_TRACE here.
echo "::add-mask::${TOKEN}"
BASIC="$(printf 'x-access-token:%s' "${TOKEN}" | base64 | tr -d '\n')"
echo "::add-mask::${BASIC}"

# 4. Does the key work? The answer goes to files in the runner's temp folder,
#    deleted straight afterwards. The key is handed to curl on its standard
#    input, so it never appears in a process list.
WORK="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
BODY="$(mktemp "${WORK%/}/core-access-body.XXXXXX")"
HEAD="$(mktemp "${WORK%/}/core-access-head.XXXXXX")"
trap 'rm -f "$BODY" "$HEAD"' EXIT

STATUS="$(printf 'header = "Authorization: Bearer %s"\n' "${TOKEN}" |
  curl --proto '=https' --tlsv1.2 -sS -K - \
    --connect-timeout 10 --max-time 30 --retry 3 \
    -H 'Accept: application/vnd.github+json' \
    -H 'X-GitHub-Api-Version: 2022-11-28' \
    -o "$BODY" -D "$HEAD" -w '%{http_code}' "${API_URL}" 2>/dev/null)" || STATUS="000"

case "${STATUS}" in
  200) ;;
  401) fail "GitHub did not accept the read-only key for the core library. It has probably expired or been revoked. Make a new one (DEV_NOTES.md, 'Building with the private core library') and replace MEEDYASUITE_CORE_READ_TOKEN in both Actions and Dependabot secrets." ;;
  403|404) fail "The read-only key is accepted by GitHub but cannot see ${CORE_REPO} (HTTP ${STATUS}). It was probably made for the wrong repository or without the 'Contents: read-only' permission, or the organisation has not approved the key yet (or single sign-on is not authorised for it). Check the key as described in DEV_NOTES.md." ;;
  000) fail "Could not reach GitHub to check the read-only key. If this keeps happening, check GitHub's status page." ;;
  *) fail "GitHub answered the key check with an unexpected status (HTTP ${STATUS}). Try the run again. If it keeps happening, check GitHub's status page; a redirect (301) means the repository may have moved, and the address in this script and the git rewrite below are written for the ${CORE_REPO} path and must be updated." ;;
esac

# Expiry warning. GitHub reports the date in a reply header, for example
# "github-authentication-token-expiration: 2027-12-18 10:00:00 UTC".
EXPIRY="$(grep -i '^github-authentication-token-expiration:' "$HEAD" | head -n 1 | sed 's/^[^:]*:[[:space:]]*//' | tr -d '\r' || true)"
DAYS_LEFT=""
if [ -n "${EXPIRY}" ]; then
  EXPIRY_DAY="${EXPIRY%% *}"
  EXPIRY_EPOCH="$(date -u -d "${EXPIRY_DAY}" +%s 2>/dev/null ||
    date -u -j -f '%Y-%m-%d' "${EXPIRY_DAY}" +%s 2>/dev/null || true)"
  if [ -n "${EXPIRY_EPOCH}" ]; then
    DAYS_LEFT="$(( (EXPIRY_EPOCH - $(date -u +%s)) / 86400 ))"
    if [ "${DAYS_LEFT}" -lt "${WARN_DAYS}" ]; then
      echo "::warning title=Core library key expires soon::The read-only key for the core library expires in ${DAYS_LEFT} day(s) (${EXPIRY_DAY}). Make a new one and replace MEEDYASUITE_CORE_READ_TOKEN in both Actions and Dependabot secrets, then delete the old key."
    fi
  fi
fi
echo "expires_in_days=${DAYS_LEFT}" >> "${GITHUB_OUTPUT_FILE}"

# 5. Use the key for the core repository ONLY. (The path is written out for
#    MWBMPartners; update CORE_REPO above if core moves to another organisation.)
git config --global \
  "url.https://x-access-token:${TOKEN}@github.com/${CORE_REPO}.insteadOf" \
  "https://github.com/${CORE_REPO}"

# 6. Make cargo use the ordinary git program (which honours the setting above).
echo "CARGO_NET_GIT_FETCH_WITH_CLI=true" >> "${GITHUB_ENV_FILE}"

echo "The read-only key for ${CORE_REPO} works and is set up for this job."
