# Design: install GAMDL and its dependencies from a verified, hash-checked file list

Date 10 Dec 2026. Design only, nothing built. Read from `work/consolidated-2026-12-09`, PyPI's JSON and provenance pages, and piwheels' JSON pages. Nothing was installed or run.

## 1. What changes, in one paragraph
Today every GAMDL install runs `pip install --upgrade --only-binary=gamdl,cryptography <range or ==version>` straight into the live Python environment (`gamdl_service.rs` `install_gamdl`, `install_gamdl_version`). pip picks the dependency versions on the day, checks no file against any list of ours, and a failure part-way can leave GAMDL half-replaced. After this change, every version MeedyaDL installs by its own choice comes from a **lock**. A lock is a list compiled into the app that names every package at one exact version, with the SHA-256 fingerprint of every file allowed for it. pip runs in its strict mode (`--require-hashes --no-deps --only-binary=:all:`). The new files are downloaded and checked before anything is touched, the old environment is copied aside first, and it is put back if anything fails. A version with no lock is never installed silently: the person is told in plain words and asked (section 5).

## 2. Where the lock lives
- `src-tauri/gamdl-locks/gamdl-<version>.txt` is ordinary pip requirements syntax: `name==version [; marker] \` followed by one or more `--hash=sha256:<64 hex>` lines. It contains nothing else: no URLs, paths, index options or `-e`.
- `src-tauri/gamdl-locks/index.toml` holds one entry per lock: `version`, `extras` (`["widevine"]` for 4.x, matching `pip_target_spec`), `exclude_newer` (the date the resolution was frozen at), `uv_version`, `covers` (platform id to the Python minors proven to have a file for every line, e.g. `linux-armv7 = ["3.11","3.13"]`), `gaps` (an uncovered combination plus its reason) and `attestation` (`"glomatico/gamdl python-publish.yml"` or `"none"`).
- **Compiled in, not fetched.** `build.rs` embeds every file in the folder (`$OUT_DIR/gamdl_locks.rs`, `rerun-if-changed`). The signed and notarised binary is then the only source, the list cannot be swapped in app data between runs, and nothing needs the network beyond PyPI. The cost: a newer list only reaches people in a MeedyaDL release.
- **First set (9 locks):** 3.9.1 (the usual install), 3.8.5 (Windows on ARM ceiling), 3.8.1 (Linux ARMv7 ceiling), 3.5.2 (`LAST_WRAPPER_V1_VERSION`, offered to wrapper-v1 users), 4.0.2, 4.1.0, 4.1.1, 4.1.2 and 4.1.3 (opt-in 4.x, so a person who chose one keeps it checked on reinstall). No lock is made for a known-bad release or for 5.x (D-113).

## 3. How a lock is made: `scripts/gamdl-lock/make_lock.py <version>`
This runs on a maintainer machine or in CI, never in the app. It installs nothing into any GAMDL environment.
1. It puts its own tools in a throwaway venv from `scripts/gamdl-lock/requirements-tools.txt` (uv and packaging, both hash-locked) with `pip --require-hashes`.
2. **Resolve:** `uv pip compile --universal --python-version 3.10 --only-binary :all: --no-build --exclude-newer <date> --generate-hashes` on `gamdl==X`, or `gamdl[widevine]==X` for 4.x. "Universal" gives one answer for every platform and Python, using markers. `--exclude-newer` makes a re-run on another day give the same answer, so the lock is reproducible.
3. **Trim and cross-check:** it keeps only wheel files whose tags fit the six targets in `scripts/gamdl-lock/targets.toml` (`packaging.tags`; Linux glibc floor 2.34, the level GAMDL's own wheels already need) and drops source packages. It re-fetches each kept file's `digests.sha256` from `https://pypi.org/pypi/<name>/<ver>/json` and stops on any mismatch with uv's value.
4. **Linux ARMv7:** PyPI has no ARMv7 wheels for Pillow, PyYAML or pycryptodome (checked). Raspberry Pi OS gets them from piwheels today through `/etc/pip.conf`. piwheels publishes `cp311` and `cp313` `linux_armv7l` builds (checked: Pillow 12.0.0 and 13.0.0, PyYAML 6.0.3, pycryptodome 3.23.0; Pillow 12.1.0 has only cp313). The script adds those fingerprints from `https://www.piwheels.org/project/<name>/json/` (`filehash`). If piwheels lacks a pinned version, it lowers that package with a recorded constraint file `scripts/gamdl-lock/constraints/<version>.txt`.
5. **Coverage:** for each platform and each Python 3.10 to 3.14, every line whose marker applies (`packaging.markers`) must have at least one compatible fingerprint. The proven pairs go in `covers`, the rest in `gaps` with a reason. It refuses to write a lock in which the version's own routine platforms lack Python 3.12 (the portable Python).
6. **Provenance (optional, warn-only now):** it reads `https://pypi.org/integrity/gamdl/<ver>/<file>/provenance` for each gamdl file and records the publisher. Checked: 3.9.1's win_amd64 wheel names GitHub `glomatico/gamdl`, workflow `python-publish.yml`. A later step may refuse a gamdl file whose publisher differs. Only gamdl's own files are checked; dependencies are not.

**Size, honestly:** 3.9.1 comes to about 45 packages. Pillow, PyYAML, aiohttp, frozenlist, multidict, propcache, yarl, charset-normalizer and cffi each need one wheel per Python version and platform, which makes about 300 fingerprints, about 28 KB. 4.x comes to about 35 packages, about 150 fingerprints, about 14 KB. The first set totals about 150 to 200 KB in the binary.

**Upkeep, honestly:** about 30 minutes per new GAMDL release (one command, then read the diff), plus a dependency refresh every month or after an advisory: re-run with a new date, then ship a release. This is no worse than today, where pip's default "only if needed" rule means installed dependencies are never updated after the first install either.

## 4. What pip is run with, in order (`services/gamdl_install/run.rs`)
pip itself, setuptools and wheel are never installed or upgraded. With `:all:` binaries no build ever happens, so build tools are not needed, and pip's known gap (it does not hash-check build dependencies) cannot arise. Every pip in the support range (Python 3.10's bundled pip 21.x and newer) supports these options.
0. **Refusals as today:** `refuse_unsupported_target`, and the 5.x refusal. Then reserve the queue's maintenance slot (`reserve_maintenance`), waiting with a progress line while a download runs. On Windows a running GAMDL holds its `.pyd` files open, which would break the swap.
1. **Choose:** `lock::choose(version, platform_id, python_minor)` returns `Listed(&Lock)` or `NotListed(reason)`. The reasons are: no lock for this version, or this Python is not in `covers`. The minor is read from the interpreter with a cleaned probe.
2. **Stage:** make `<app data>/gamdl-install/stage-<n>/` and write `requirements.txt` from the embedded lock (owner-only). Check free space: the wheels plus a copy of site-packages, plus 20%.
3. **Download and check (network):** `python -m pip download --require-hashes --no-deps --only-binary=:all: --no-input --disable-pip-version-check -d <stage>/wheels -r <stage>/requirements.txt`. On linux-armv7 only, add `--extra-index-url https://www.piwheels.org/simple`. An extra index adds no trust, because each file must match a listed fingerprint; for the same reason a company's own PyPI mirror set in pip.conf keeps working. A failure here (offline, a mismatch) deletes the stage, and the live environment has not been touched.
4. **Copy aside:** copy site-packages (`sysconfig` `purelib`, the same as `platlib` on all six platforms) to `<stage>/previous/`, on the same volume as app data so it can later be renamed back. Write `<stage>/IN_PROGRESS`.
5. **Install, offline:** `python -m pip install --require-hashes --no-deps --only-binary=:all: --no-index --find-links <stage>/wheels --force-reinstall --no-input --disable-pip-version-check -r <stage>/requirements.txt`. `--force-reinstall` makes sure a same-version copy installed earlier without the check is replaced. `--no-index` means only the checked files can be used.
6. **Accept:** one cleaned `python -c` reports the version and location of every locked package (`importlib.metadata`). Each must match its lock line and sit in the expected site-packages, which catches a pip config that redirects with `user=` or `target=`. Then GAMDL must start (`python -m gamdl --version` for 3.x, an import of `gamdl.cli` for 4.x, 60-second limit). `pip check` is not used: packages left over from the old version would fail it falsely.
7. **On failure at 5 or 6:** delete site-packages, rename `previous/` back, probe again, and show: "The GAMDL update did not finish, so your previous GAMDL <N> has been put back." **On success:** delete the stage, write `<app data>/gamdl-install/installed.json` (`version`, `checked: true`, the lock's own SHA-256, time), refresh the capability cache, and write one activity-log line: "GAMDL X installed; every file matched MeedyaDL's list."
8. **Power cut or crash:** at start-up, before the queue is restored, a stage holding `IN_PROGRESS` and `previous/` is put back the same way, with one log line.

## 5. A version with no lock, or a Python the lock does not cover (settled from the principles)
This covers above-ceiling "Untested" upgrades, any version typed on the Tools screen, and for example a Raspberry Pi running Python 3.12. The backend returns a typed error `NeedsConsent{version, reason}`. The frontend shows one question, in the existing untested-upgrade dialog, the Tools version dialog or the wizard's GAMDL step: "MeedyaDL has no checked list of files for GAMDL X on this computer, so it cannot make sure the files are exactly the expected ones. It can install it the usual way, without that check. Recommended: keep GAMDL N." Only a person's yes sends `accept_unchecked: true`. Then today's command runs unchanged (same `--only-binary=gamdl,cryptography`, same `--upgrade` or `--force-reinstall` per route, source builds still allowed), wrapped in the same steps 0, 2, 4, 6 (version only) and 7. The marker is written with `checked: false`, and the Tools screen says "Installed without MeedyaDL's file check".
**Ruled out:** building a list at run time from PyPI's own fingerprints. They come from the same server as the files, so the list would prove nothing and only look reassuring. Also ruled out: refusing outright, because people would lose untested upgrades, downgrades and uncovered Pythons, which the owner said must stay.

## 6. Cleaned environment, every Python subprocess (`utils/python_env.rs`)
One helper, `python_command(bin)`, is used for every Python run: pip, the venv creation, probes, `pip show` and both GAMDL commands.
- **Removes:** `SSLKEYLOGFILE` (it would let a recording of the TLS traffic be decrypted later), `PYTHONPATH`, `PYTHONHOME`, `PYTHONSTARTUP`, `PYTHONUSERBASE`, `PYTHONINSPECT`, `PYTHONBREAKPOINT` and `APPLE_AUTH_*`.
- **Sets:** `PYTHONNOUSERSITE=1` and `PYTHONSAFEPATH=1` (the second is ignored on 3.10; nothing replaces it there).
- **For pip only:** removes every `PIP_*` variable except `INDEX_URL`, `EXTRA_INDEX_URL`, `CERT`, `CLIENT_CERT`, `PROXY`, `TRUSTED_HOST`, `TIMEOUT`, `DEFAULT_TIMEOUT`, `RETRIES`, `CACHE_DIR` and `NO_CACHE_DIR`. This drops `PIP_TARGET`, `PIP_PREFIX`, `PIP_ROOT`, `PIP_USER` and `PIP_CONSTRAINT`, each of which could send the install somewhere else.
- **Keeps:** `HTTP(S)_PROXY`, `ALL_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `REQUESTS_CA_BUNDLE` and `CURL_CA_BUNDLE`.
- **Not used:** `python -I`. It would also drop the UTF-8 settings the 4.x command relies on; that is a possible follow-up using `-X utf8`.
- The existing `GAMDL_*` removal stays.

## 7. Code
- New `services/gamdl_install/{mod.rs, lock.rs, run.rs}`.
- `lock.rs` parses and validates the embedded locks at first use. A malformed lock makes that version `NotListed`; it never falls back to an unchecked install.
- `gamdl_service::install_gamdl` and `install_gamdl_version` become thin callers. `routine_install_spec` becomes `routine_install_target(installed, platform) -> String`: the platform's ceiling, or the 4.x the person chose, or 4.0.0 and 4.0.1 moved to 4.0.2, with the same rules as today.
- `pip_version_spec` is no longer used to install.
- The IPC commands `install_gamdl`, `install_gamdl_version` and `upgrade` gain `accept_unchecked: Option<bool>` (`commands/dependencies.rs`, `commands/updates.rs`), and the matching TypeScript wrappers and three dialogs change.
- `spotify_service.rs` (votify) and `pip_engine_service.rs` install into the **same** environment and can replace shared packages. After either runs `pip install`, it sets `installed.json` to `checked: false`, so nothing claims a check that no longer holds. Locking votify is a follow-up issue (it is developer-only today).
- Help: `help/tools.md` gets a plain fold-out. The handoff and CLAUDE.md are updated. A decision record is added (next free number; D-115 looks unused on this branch, so confirm).

## 8. Tests
- **Rust:**
  - The arguments for a listed install always include `--require-hashes`, `--no-deps` and `--only-binary=:all:`, with `--no-index` in phase 2.
  - A source scan: outside `gamdl_install` and the two votify/engine files, no `"pip", "install"` appears, and every `Command::new` on a Python binary goes through `python_command`.
  - A `NotListed` without consent returns `NeedsConsent`, and no routine code path can pass `accept_unchecked`.
  - `routine_install_target` keeps each of today's `routine_install_spec` cases.
  - Every embedded lock parses, each line has at least one fingerprint, pins are `==` only, and no other options appear.
  - With a fake runner: a phase 3 failure leaves no copy and no change; a phase 5 failure, an acceptance failure, or a crash marker each restore and probe again.
  - The cleaned environment drops `SSLKEYLOGFILE` and `PYTHONPATH` but keeps `HTTPS_PROXY` and `SSL_CERT_FILE` (read through `as_std().get_envs()`).
- **CI, every PR:** `tools/audit-checks/check_gamdl_locks.py` (standard library only, `•` findings under a `###` heading, plus a self-test). It checks:
  - every version the app names by itself has a lock: `recommended_version`, `maximum_tested_version`, each `[gamdl.platform_ceilings]` value, `LAST_WRAPPER_V1_VERSION`, and the 4.x fix target in `KNOWN_BAD_VERSIONS`;
  - no lock exists for a known-bad release or a refused major version;
  - the index and the files match one to one;
  - the format rules hold;
  - each routine version covers its platforms for Python 3.12, and every gap has a reason.
- **CI, weekly and when a lock changes:** `.github/workflows/gamdl-locks.yml` re-runs `make_lock.py --check` with each lock's recorded date and uv version, and the output must be identical. It also asks OSV about every pinned package and version, and checks provenance. Findings go to one tracking issue, updated in place (the `channel-security-audit.yml` pattern).

## 9. What the Opus reviewer must check
1. **No silent skip.** Trace every route that reaches pip: the wizard, Tools Install, Reinstall and typed version, the Updates upgrade, a routine reinstall of a 4.x, the repairs path and start-up. Each must either use a lock in strict mode or stop at a question the person answered. Also check: a malformed lock, an uncovered Python, a pip config file, `PIP_*` variables and a mirror cannot turn checking off or redirect the install unnoticed; the acceptance step catches a wrong location; and votify and engine installs mark the record unchecked.
2. **No bricked install.** Every failure after step 4 restores. A crash restores at start-up. The restore itself is probed. The free-space check comes before the copy. Windows file locks cannot occur during the swap (maintenance slot). A failed restore says plainly what is wrong and never deletes the copy aside.
3. **Nothing lost.** Platform ceilings, known-bad refusals, keeping a chosen 4.x, downgrades, system-Python venvs on 3.10 to 3.14, ARMv7 through piwheels, offline (the old copy is kept, with a plain message), proxies and company CA certificates.
4. **The lock file itself:** markers that pip evaluates under `--no-deps`; the Linux glibc floor; and whether `uv --universal` chose versions with no wheel for one of our targets (the coverage step must catch this).

## 10. Real-machine checks (after the alpha, D-108)
- A listed install of 3.9.1 on macOS (portable 3.12), Windows x64, Linux x64 and aarch64.
- 3.8.5 on Windows on ARM.
- 3.8.1 on Raspberry Pi OS bookworm (3.11) and trixie (3.13), with and without `/etc/pip.conf`.
- System-Python venvs on Ubuntu 22.04 (3.10, pip 22.0.2) and Homebrew 3.14.
- Opt-in 4.1.3, listed and unlisted (the consent dialog).
- A downgrade to 3.5.2.
- A company proxy with its own CA (`SSL_CERT_FILE`, `PIP_CERT`).
- Offline, and the network cut during phase 3.
- A power cut or kill during phase 5, then the next start-up.
- A deliberately corrupted wheel in the stage.
- How long the backup copy takes on a slow disk.
