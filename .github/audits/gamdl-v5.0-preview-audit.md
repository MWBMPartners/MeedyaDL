<!-- Copyright (c) 2024-2026 MeedyaSuite. MIT licence. -->
# GAMDL 5.x (preview branch) Audit — 10 Dec 2026

> **Status (18 Dec 2026):** superseded by the audit of the released 5.0, `.github/audits/gamdl-v5.0-audit.md`; where the two differ, that one is right. The text below is kept as written.


**Verdict: not installable yet and must stay refused. MeedyaDL can prepare now without changing anything for GAMDL 3.x or 4.x. Every GAMDL 4 download command MeedyaDL builds today would be rejected by 5.x before anything downloads, and the way a person signs in changes completely.**

**This is a reading of source code. Nothing was installed, built or run.** Source read: glomatico/gamdl `origin/5.x` at `6b6514d` (9 Dec 2026), compared with tag `v4.1.3` (19 commits, 135 files); PyPI's data for `gamdl` and `cryptography` (10 Dec 2026); GitHub's licence data for the two new sub-projects; MeedyaDL `alpha` at `94b950c8`. The two sub-projects (`native/vendor/apple-auth`, `vendor/kotone`) were not checked out; they are described from `.gitmodules`, `build_support/` and the notices files.

Plain words used below. **Apple Account sign-in:** GAMDL 5 signs in to the person's own Apple Account with their email, password and (when Apple asks) a verification code, and keeps the result in a file. **Account file:** that file (`apple-auth.json`); it holds a long-lived sign-in and a device identity, so it is as sensitive as a password. **Fallback unlocking:** Widevine or PlayReady, used when the default way of unlocking a song is not available, and for music videos.

## Status of the branch

- Version string `5.0` (two parts) in `pyproject.toml` and `src/gamdl/__init__.py`; one earlier commit used `5.0.0.dev0`. Marked "Development Status :: 4 - Beta".
- **Not on PyPI.** On 10 Dec 2026 PyPI's newest release is 4.1.3. Nothing is released, so everything below can still change.
- The branch is moving: an option alias (`--apple-auth-state-dir`) exists only to cover an earlier spelling on the same branch, and the last commit (9 Dec) changes sign-in handling.

## Command line

Started the same way as 4.x: the `gamdl` script is `gamdl.cli.main:main` (so MeedyaDL's `python -c` launcher still works), the group options `--config` and `--no-config` are unchanged, downloading is still the `rip` command, and every option can still be set from a `GAMDL_…` environment variable (MeedyaDL already removes those).

### `rip` options removed (5.x stops with "No such option", exit 2)

| 4.1.3 option | 5.x |
| --- | --- |
| `--auth-mode wrapper\|cookies\|media-user-token` | removed; there is only one way to sign in |
| `--cookies-path` | removed; cookies are not used at all |
| `--wrapper-url` (default `http://127.0.0.1:8080`) | removed; the wrapper client (`api/wrapper.py`) is deleted |
| `--media-user-token` | removed |
| `--drm-backend widevine\|playready` | replaced by `--drm-fallback` |
| `--device-path` | split into `--widevine-device-path` and `--playready-device-path` |

### `rip` options added

| Option | Default | Meaning |
| --- | --- | --- |
| `--apple-auth-path` (alias `--apple-auth-state-dir`) | `~/.gamdl/apple-auth.json` | Where the account file is. A folder given here is turned into `<folder>.json`. |
| `--drm-fallback auto\|widevine\|playready` | `auto` | Fallback unlocking. `auto` picks PlayReady only if a PlayReady device file is given, otherwise Widevine. |
| `--disable-kotone/--no-disable-kotone` | off | Turns off the default way of unlocking songs and uses only the fallback. GAMDL warns that lossless (ALAC) may then be refused. |
| `--widevine-device-path` | none (a built-in default device) | Widevine device file. |
| `--playready-device-path` | none | PlayReady device file. |

Every other `rip` option is unchanged from 4.1.3, with the same spellings and defaults. This includes `--output-dir`, `--temp-path`, `--overwrite`, the codec, height and container options, the cover options, `--exclude-tags`/`--no-tag`, the lyrics options (`ttml`/`enhanced-ttml` still accepted), the eight template options, `--truncate`, `--save-playlist`, `--artist-auto-select`, `--no-progress`, `--no-database` and `--no-tracebacks`. The song codec names are also unchanged.

### New `auth` command

`gamdl [--config PATH] auth [--apple-auth-path P] [--sign-in-again] [--logout]` (`cli/commands/auth.py`).
- Signing in **needs a YAML settings file** ("'gamdl auth' requires YAML configuration" with `--no-config`) **and an interactive terminal**. It writes `auth.apple_auth_path` into that settings file.
- `--logout` works with `--no-config`. It removes the saved sign-in from the account file but keeps the device identity, and it does not sign the device out on Apple's side.
- It prints "Apple Account authenticated; settings saved.", "Local Apple Account session removed. Device identity retained." or "No saved Apple Account session to remove."

### Settings file (YAML, `~/.gamdl/config.yml`, unchanged location)

The `auth` section loses `mode`, `cookies_path`, `wrapper_url`, `media_user_token`, `drm_backend` and `device_path`, and gains `drm_fallback`, `disable_kotone`, `widevine_device_path`, `playready_device_path` and `apple_auth_path`. Old keys are moved across when GAMDL reads the file (`_migrate_legacy_auth`). MeedyaDL passes `--no-config`, so none of this applies to downloads.

## Sign-in (what MeedyaDL must do or ask of the person)

- **One method:** an Apple Account email and password, plus a verification code if Apple asks. GAMDL keeps the result in the account file and reuses it on later runs. The developer token and music token are fetched from that sign-in in memory and are never written down (`api/apple_music/app/client.py`, `credentials.py`).
- **Questions need a terminal.** If there is no saved sign-in, or Apple rejects the saved one (HTTP 401 when the token is exchanged), `rip` asks for the email, password and code at a full-screen prompt. MeedyaDL closes the program's input, so each question fails at once. The run then ends with exit code 1 and these lines:
  `Errors (1):` / `  ✗ Session: Apple Account email: requires an interactive terminal`. The other two possible questions are `Password:` and `Two-factor authentication code:`. In 4.x the first question was `Apple ID:`.
- **One run per account file at a time.** GAMDL locks the account file for the whole run and does not wait for the lock (`state.py`, `FileLock(timeout=0)`). A second run started meanwhile ends at once with `  ✗ Session: Another process is using this Apple Account device.` The account file is rewritten (all at once, with private permissions) on every run.
- **Cookies and the wrapper are gone.** A wrapper set up for 4.x is simply not used. Nothing in GAMDL 5 moves a person from cookies or the wrapper to the new sign-in; its settings migration just drops the old keys.
- **What the person must provide:** their Apple Account email and password, once, and a verification code when Apple asks. Nothing else is needed for songs. A Widevine device file stays optional, as before.
- **Legal, privacy and security concerns (for the maintainer, not for help pages):**
  - GAMDL 5 signs in **as if it were Apple's own app on another device**. This uses a bundled third-party sign-in library (`apple-auth`, v0.1.3, pushed to GitHub on 10 Dec 2026), and the device identity is kept in the account file. Apple may see a new device sign-in, may send a verification code to the person's other devices, and could treat the account as misused. That risk falls on the person, so they must be told plainly before they sign in.
  - **Whoever runs the sign-in sees the password.** If it is MeedyaDL, the password passes through MeedyaDL. It must never be stored, logged or included in a crash report.
  - **The account file is a long-lived credential.** It must never be included in settings exports, imports, backups, crash reports or logs. It must be kept private, and it must never be lost by a data move (`bundle_migration.rs`).
  - "Sign out" (`--logout`) does not end the sign-in on Apple's side. The person has to remove the device from their Apple Account themselves.
  - New native code handles the password. MeedyaDL cannot verify it. The wheels are built by upstream CI from submodules pinned by commit.

## Output text and exit codes

`cli/output.py`, `progress.py`, `download/path_formatter.py`, `media/cover.py` and `media/song/lyrics.py` are **unchanged**. The per-item lines (`✓`/`↷ title: outcome → path`, `✗ label: message`), `✓ Authenticated`, `Errors (N):`, the `Finished: …` summary, "No supported media found at this URL." and the exit codes (0 = all done, 1 = something failed or the run could not start, 2 = command-line mistake) are the same as in 4.x.

Messages changed in `cli/errors.py` (`short_error`):
| 4.1.3 | 5.x |
| --- | --- |
| `Authentication failed (check cookies or wrapper login)` | `Authentication failed (check your Apple Music sign-in)` |
| `Apple Music or wrapper request failed (HTTP N)` | `Apple Music request failed (HTTP N)` |
| `Unexpected Apple Music or wrapper API response` | `Unexpected Apple Music API response` |
| every wrapper message (`Unsupported Wrapper v2 …`, `Wrapper login failed`, …) | gone |
| — | an `AppleStoreError` is printed **word for word** |

The `AppleStoreError` messages that can appear after `✗ Session:` or `✗ <title>:` (`app/client.py`, `app/state.py`): `Apple Account sign-in is required.` · `An Apple Account email and password are required.` · `Apple requested a verification code.` · `An Apple verification code is required.` · `Another process is using this Apple Account device.` · `Could not access the Apple Account file.` · `Could not read the saved Apple Account state.` · `Invalid Apple Account file size.` · `The legacy Apple Account device is missing its identity.` · `Could not save the Apple Account file.` · `The bundled Apple Account client is unavailable. Reinstall or rebuild Gamdl.` · `An Android Music Store session is required.` · `Could not read the saved Store session.` · `The saved Store session is missing its device information.` · `Store returned HTTP N` · `Store returned an invalid document.` · `Store returned an unexpected document.` · `Store reported a missing FairPlay token (HTTP 200, …).` · `Store declined the request (HTTP 200, m-allowed=false).` · `Store reported a failure in its HTTP 200 response.` · `Store did not issue a music token.` · `Store returned an invalid music token.` · `Apple Store authentication was rejected.` · `Apple Account device request failed (native status N).` · `The Apple Store client is closed.` · `Store playback did not include the requested song.` · `Store did not grant a valid playback lease duration.`
"Could not connect to the Apple Store." is a network error, so it is printed as `Network request failed`.

New unlocking set-up messages (`drm/service.py`) are shown as `DRM backend configuration failed`: "FairPlay uses the Apple Account device" and "DRM fallback must be auto, widevine or playready". The warning `! ALAC selected without Wrapper…` is replaced by `! Kotone is disabled. ALAC may be unavailable through Widevine/PlayReady because Apple may refuse lossless licenses.` (printed only with `--disable-kotone`).

## Files written

- Names, folder and file templates, covers and lyrics sidecars are unchanged, because the formatter, cover and lyrics code is untouched.
- **Tags:** song tags for the non-web formats now come from Apple's store answer instead of the wrapper's. **Music-video tags now come only from that answer.** The iTunes music-video lookup in `tag_resolver.py` was removed. The music video's album name, album ID and so the album-or-no-album folder choice may differ from 4.x. This is unmeasured.
- New files in GAMDL's own folder: `~/.gamdl/apple-auth.json`, `apple-auth.json.lock`, and short-lived `.apple-auth.json.*` temporary files. MeedyaDL can put all of these elsewhere with `--apple-auth-path`. With `--no-config` and `--no-database`, no `config.yml` or `media.sqlite3` is written.

## Python, platforms and packages

- `requires-python >=3.10`. The compiled part is still `cp310-abi3` (pyo3 0.30), so it fits the portable Python 3.12 and a reused Python 3.10 or newer.
- The release workflow still builds **five wheels**: macOS universal2, Linux x86_64 and aarch64 (manylinux2014), Windows x64 and Windows ARM64. There is still **no 32-bit ARM Linux wheel**. Building from source now needs Rust, a C++20 compiler, CMake and internet access, so MeedyaDL's `--only-binary=gamdl` must stay.
- **Build backend:** a custom `build_support/backend.py` that stages the vendored code, then hands over to maturin. Both sub-projects are compiled into the wheel or copied into it (`gamdl._vendor`), so a plain `pip install gamdl==5.0` will need nothing extra **once it is published**.
- **Windows on ARM:** `cryptography>=41.0` (no upper limit) is now a main requirement. PyPI has Windows ARM64 builds for 46.0.0–46.0.3 and 51.0.0–51.0.1, so this should install. That needs a real-machine check before the `windows-aarch64 = "3.8.5"` limit can be raised for 5.x.

## Dependencies and licences

| Component | How it arrives | Licence | Note |
| --- | --- | --- | --- |
| apple-auth 0.1.3 (`98c862f`) | compiled into `gamdl._native` plus private Python modules | MIT (GitHub) | sign-in library; see the concerns above |
| Mbed TLS 3.6.8 | compiled in | Apache-2.0 | |
| nlohmann/json 3.12.0 | compiled in | MIT | |
| libplist 2.7.0 (Linux, Windows) | **statically linked** | **LGPL-2.1-or-later** | GAMDL ships the source and relink steps in its source package. MeedyaDL installs from PyPI and does not pass the wheel on itself. If the MeedyaSuite-tools mirror ever hosts GAMDL wheels, the LGPL duties apply (#1509). |
| Kotone 0.2.0 (`ed1618b`) | copied in (`gamdl._vendor.kotone`) | MIT (GitHub) | default way of unlocking songs |
| cryptography ≥41 | pip | Apache-2.0 or BSD-3-Clause | now a main requirement |
| filelock ≥3.20,<4 | pip | MIT (4.4.2; older releases used the Unlicense) | |
| pywidevine (`[widevine]` extra) | pip | **GPL-3.0** | unchanged from 4.x |
| pyplayready (`[playready]` extra) | pip | **CC BY-NC-ND 4.0** | unchanged; MeedyaDL still must not install it |

No component has no licence at all. `THIRD_PARTY_NOTICES.md` and the licence notes need the new rows when 5.x is offered.

## MeedyaDL touchpoints

| Touchpoint (file → function) | What breaks on 5.x | Severity |
| --- | --- | --- |
| `gamdl_capabilities.rs` → `cli_generation_of` | maps major 5 (and `5.0.0.dev0`) to `V4`, so 5.x would get the 4.x command | High (hidden while refused) |
| `gamdl_capabilities.rs` → `HIGHEST_DRIVABLE_MAJOR = 4`, `is_beyond_drivable_major`; `gamdl_service.rs` → `refuse_unsupported_target` | correctly refuses 5.x at install. Nothing refuses at download time if a 5.x is found installed. | Protective; add a download-time guard |
| `gamdl_options.rs` → `to_cli_args_v4` | sends `--auth-mode`, `--cookies-path`, `--wrapper-url`, `--wrapper-decrypt-*`, `--device-path`; 5.x exits 2 on the first one | **Critical** |
| `gamdl_service.rs` → `build_gamdl_v4_command` (input closed) | with no saved sign-in, every run fails at `Session` | **Critical**, needs a sign-in flow |
| `download_queue` (music-video companion during the extra-format runs; extra lyrics runs; repairs) | two GAMDL runs at once → `Another process is using this Apple Account device.` | High |
| `gamdl_capabilities.rs` → `wrapper_era_of`, `wrapper_requirement_of`, `GamdlFeature::{WrapperUrl, WrapperSessionApi}` | report 5.x as "Wrapper v2 1.x", so wrapper checks and wrapper advice would be shown | Medium |
| `update_checker.rs` → `wrapper_note_for_change`, `wrapper_name_for_target` | would tell people that 5.x needs Wrapper v2 1.x | Medium |
| pre-download checks: `check_cookies_before_download`, `check_wrapper_*_health` (`health_check_service.rs`, `DownloadForm.tsx`) | a missing or expired cookies file **blocks** a download that 5.x does not need cookies for; wrapper warnings are meaningless | High |
| `process.rs` → `GAMDL_V4_FIXED_ERRORS`, `gamdl_v4_error_core` | the three renamed messages and the store messages are not known, so the song title is not split off the message reliably | Medium |
| `process.rs` → `is_credentials_prompt_refused`, `classify_gamdl_v4_session_failure` | look for `Apple ID:` and work only when the wrapper is on; the 5.x sign-in failure would get cookie or wrapper advice | Medium |
| `models/gamdl_options.rs` → `is_wrapper_dependent_runtime` (`AssetsApiUnlocksLossyCodecs`) | marks ALAC as "needs Wrapper"; on 5.x nothing needs one | Low |
| `options.rs` → `plan_drm_backend_on_gamdl_4`; settings `drm_backend`, `prd_path`, `wvd_path` | PlayReady and the device file are now chosen with different options | Low (the device file is part of the Critical row) |
| `retry_without_wrapper`, `auto_retry_without_wrapper` | meaningless on 5.x | Low |
| `gamdl_capabilities.rs` → `pip_target_spec` | gives `gamdl[widevine]==5.0` only because 5 counts as `V4`; correct, but by accident | Low |
| Settings UI (Wrapper, cookies, `GamdlFourNote`), `useGamdlCapabilities`, help pages `cookie-management.md` and `wrapper.md` | describe the wrong sign-in for 5.x | Medium |
| `scripts/smoke-tests/gamdl_live_smoke.py` | its 4.x leg sends `--auth-mode` | Medium (test tool) |
| `bundle_migration.rs`, settings export and import, backups, crash reports | must handle the new account file | Medium (when 5.x is enabled) |
| music-video placement (album folder or `{artist}/Music Videos`) | tag source changed; placement may change | Low, unmeasured |
| Library check, lyrics pass, companions' naming, `parse_gamdl_v4_line`, stall limit | no change (output, names and options are the same) | None |

## Not checked, stated plainly

- Nothing was run. Whether sign-in works, how long a saved sign-in lasts, what Apple shows to the account owner, and how often a verification code is asked for are all unknown.
- The compiled wheels and both sub-projects' code were not inspected. Licences are taken from GitHub's data and GAMDL's notices.
- Whether 5.x tags and placement match 4.x on real songs and music videos.
