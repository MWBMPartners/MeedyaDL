<!-- Copyright (c) 2024-2026 MeedyaSuite. MIT licence. -->
# Plan: getting MeedyaDL ready for GAMDL 5 without touching 3.x and 4.x

> **Status (18 Dec 2026):** GAMDL 5.0 is released. Stage 1 is done on `alpha` and was refreshed for the release (D-119); Stage 2 waits for the maintainer's own trial (D-120). See `.github/audits/gamdl-v5.0-audit.md`. The text below is kept as written.


Read with `audit.md` (same folder). **Ground rule for every step:** commands, settings, messages and decisions for GAMDL 3.x and 4.x stay **byte for byte the same**. Each step's Opus review checks that first, using the golden tests from step 1.1. Builders: Sonnet at medium effort (Haiku where marked). Reviews: Opus at high effort. Name the model in every agent brief.

**Likely to change before 5.0 is released** (the branch is moving; build these as thin, replaceable pieces, or wait): the sign-in option names and prompts, the `AppleStoreError` wording, `--drm-fallback` and `--disable-kotone`, the version string form (`5.0` or `5.0.0.devN`), and the dependency list. **Likely stable:** every other `rip` option, the result-line formats, the exit codes and the `gamdl.cli.main:main` entry point.

## Stage 1 — safe preparation (can ship now, no behaviour change for 3.x or 4.x)

**1.1 Golden tests first (Sonnet; Opus review).** Write these before any other change, and see them pass on unchanged code.
- `src-tauri/src/models/gamdl_options.rs`: `golden_v3_cli_args` (`to_cli_args` for a matrix of about 12 option sets × detected 3.5.2, 3.8.5, 3.9.1) and `golden_v4_cli_args` (`to_cli_args_v4` × 4.0.0, 4.0.2, 4.1.0, 4.1.3, wrapper on and off, word-timed lyrics, the cover and exclude-tag cases). Expected output is kept as checked-in text files under `src-tauri/src/models/golden/`.
- `gamdl_service.rs`: `golden_v4_args` (`gamdl_v4_args`, including the refusals) and `golden_install_specs` (`routine_install_spec`, `pip_target_spec`, `pip_version_spec_for_platform`, `refuse_unsupported_target`) for 3.9.1, 4.0.0, 4.0.2, 4.1.3, 5.0, `5.0.0.dev0` and `0!5.0` on all six platform IDs.
- `gamdl_capabilities.rs`: `golden_feature_table` (every `GamdlFeature` × 3.0, 3.6, 3.8.2, 3.9.1, 4.0.0, 4.0.2, 4.1.0, 4.1.2, 4.1.3, 5.0, plus an unknown version), and `golden_wrapper_tables` (`wrapper_era_of`, `wrapper_requirement_of`). The 5.0 rows record **today's** answers. Steps 1.3 and 1.4 change only those rows, and the diff of the expected-output file must show nothing else.
- `utils/process.rs`: `golden_v4_line_corpus`. Run `parse_gamdl_v4_line`, `gamdl_v4_error_core`, `classify_error`, `is_gamdl_v4_drm_setup_error`, `classify_gamdl_v4_session_failure` and `is_format_not_offered_line` over every 4.x line already in the tests, plus the 4.1.3 messages in `cli/errors.py` and `api/wrapper.py`.
- Opus checks that the matrix covers every option the two builders read, and that none of the expected-output files was written from the code it tests without being read through.

**1.2 A fifth command generation that is never used (Sonnet; Opus review).**
- `gamdl_capabilities.rs`: add `GamdlCliGeneration::V5`. `cli_generation_of` returns `V5` for major 5 or more. Add `uses_rip_command(gen)` (`V4 | V5`). Keep `HIGHEST_DRIVABLE_MAJOR = 4`; the existing test that pins it stays.
- Go through every `== GamdlCliGeneration::V4` (`git grep -n "GamdlCliGeneration::V4"`): `routine_install_spec`, `pip_target_spec`, `idle_minutes_for`, `RunFolder::apply`, the lyrics-pass and companion checks, and `get_gamdl_capabilities` (`gamdl_v4`). For each, decide whether "rip-style" (`uses_rip_command`) or "exactly 4" is meant, and write down why in a comment. `pip_target_spec` becomes `uses_rip_command` (same output for 4.x).
- `gamdl_service.rs` → `build_gamdl_command`: if the generation is `V5`, refuse with a plain message ("This GAMDL is newer than this MeedyaDL can use; reinstall the recommended version in Settings > Tools") rather than build a 4.x command. Do the same for any detected major above `HIGHEST_DRIVABLE_MAJOR`.
- Tests: `v5_is_its_own_generation`, `dev_version_reads_as_v5`, `build_refuses_v5_while_not_drivable`. Golden files are unchanged.

**1.3 Wrapper questions answered "no wrapper" for 5.x (Sonnet; Opus review).**
- `wrapper_era_of` and `wrapper_requirement_of` return `None` for major 5 or more, through a new `gamdl_uses_wrapper(version) -> bool` (true for 3.0–4.x only). Add an upper bound (`!is_version_at_least(v, "5.0")`) to `GamdlFeature::WrapperUrl` and `WrapperSessionApi`.
- Add `GamdlFeature::AppleAccountSignIn` (`>= 5.0`) and `FallbackUnlockOptions` (`>= 5.0`). Leave the `GamdlFour*` gates open-ended: those options still exist in 5.x.
- `is_wrapper_dependent_runtime`: on `AppleAccountSignIn`, nothing needs a wrapper.
- `update_checker.rs` → `wrapper_note_for`: when the target does not use the wrapper, give one fixed sentence ("GAMDL 5 does not use the wrapper or cookies; you will sign in with your Apple Account instead"). Raise this sentence only for people who use the wrapper or cookies, as D-004 does.
- Opus checks that only the 5.0 rows changed in `golden_feature_table` and `golden_wrapper_tables`, and that no 4.x wrapper note changed.

**1.4 5.x messages known in advance (Haiku builds; Opus review).** *Wording may change: keep it in one list.*
- `process.rs`: add the three renamed messages and every `AppleStoreError` sentence from the audit to `GAMDL_V4_FIXED_ERRORS` (only additions). Add `GAMDL_V5_SIGN_IN_NEEDED` (`Apple Account sign-in is required.`, the three "…requires an interactive terminal" prompts with labels `Apple Account email:`, `Password:`, `Two-factor authentication code:`, `Authentication failed (check your Apple Music sign-in)`, `Apple Store authentication was rejected.`) and `GAMDL_V5_ACCOUNT_BUSY` (`Another process is using this Apple Account device.`).
- New `classify_gamdl_v5_session_failure(message, core) -> Option<&'static str>` giving `apple_account_sign_in_needed`, `apple_account_busy` or `apple_account_file_problem`. It is **called only when the generation is V5**, so 4.x sorting cannot change. Add plain-English guidance for the three new categories in `error_guidance`.
- Tests: one per source string, with the GAMDL file named beside each fixture (`cli/errors.py`, `app/client.py`, `app/state.py`, `cli/prompts.py`). `golden_v4_line_corpus` must be unchanged.

**1.5 The 5.x command, built but unreachable (Sonnet; Opus review).** *Sign-in part likely to change; build after 1.1–1.4, or wait for a 5.0 pre-release.*
- `gamdl_options.rs`: split `to_cli_args_v4` into `rip_shared_args()` (everything from "Audio and video" to `--no-tracebacks`) and `sign_in_args_v4()`. `golden_v4_cli_args` must stay identical. Add `to_cli_args_v5 = sign_in_args_v5() + rip_shared_args()`. `sign_in_args_v5`: `--apple-auth-path <file>`, `--language`, and `--widevine-device-path` from `wvd_path`. It never sends `--auth-mode`, cookies, wrapper, `--drm-fallback` or `--disable-kotone` (GAMDL's defaults).
- `gamdl_service.rs`: `gamdl_v5_args` reuses `gamdl_v4_args`'s checks (output folder, lyrics-only refusal) and adds `--apple-auth-path`. Test `v5_args_have_no_removed_option` checks against the 5.x option list copied from `cli/options.py` at `6b6514d`.

**1.6 Paperwork (Haiku).** Put `audit.md` into `.github/audits/gamdl-v5.0-preview-audit.md`. Open issues for each Stage 2 item and each decision. Add one line to `.claude/CLAUDE.md`'s GAMDL 4.x bullet pointing to the audit.

## Stage 2 — 5.x as an opt-in, untested upgrade (only after 5.0 is on PyPI, the audit is redone against the release, and the decisions are taken)

- **2.1 Switch:** `HIGHEST_DRIVABLE_MAJOR = 5`. `tool-versions.toml` stays at 3.9.1, so 5.x is installed only on purpose from Settings > Tools, as 4.x is. Keep `--only-binary` for `gamdl` and `cryptography`. The ARMv7 and Windows-ARM ceilings are unchanged until Stage 3. (Sonnet; Opus review)
- **2.2 Account file (settled from principles):** MeedyaDL's own private file at `<app data>/gamdl/apple-auth.json`, always passed with `--apple-auth-path`, never GAMDL's home folder (this avoids clashing with a person's own GAMDL). Keep it out of settings export and import, backups, crash reports and logs (add tests like the `saved-keys.json` ones). Include it in `bundle_migration.rs` moves, because it is the only good copy of the sign-in. Settings shows "Signed in / Not signed in" from the file's presence and the last run's result. Sign out runs `--no-config auth --logout --apple-auth-path …`, and the screen says the device must also be removed from the Apple Account. (Sonnet; Opus review)
- **2.3 Sign-in flow:** as the maintainer decides (see Decision 1 in the summary). Whatever is chosen, the password is never stored or logged, and a refused sign-in or busy account is reported in plain words. (Opus designs; Sonnet builds; Opus review)
- **2.4 One GAMDL at a time on 5.x:** an app-wide async lock taken around every GAMDL process start when the generation is V5. This covers the main run, extra-format runs, the music-video companion, the word-lyrics pass and repairs. It is never held across anything else. On 3.x and 4.x the lock is not taken. Before building, list from the code which runs can overlap. (Sonnet; Opus review)
- **2.5 Checks before downloading:** on V5, skip the cookie gate and the wrapper health checks, and check "signed in" instead. MeedyaDL's own cookie uses (word-by-word lyrics lookup) carry on as they are. `retry_without_wrapper` is never started on V5. (Sonnet; Opus review)
- **2.6 Screens and help:** hide the Wrapper settings and cookie sign-in for GAMDL on V5, keeping their saved values. Add an Apple Account section and a `gamdl_v5` capability for the page. Help pages say what the person does and what it means for their account, never how content is unlocked. Update `THIRD_PARTY_NOTICES.md` and the licence notes with the rows in the audit. (Sonnet; Opus review of the wording)
- **2.7 Smoke test:** add a 5.x leg to `scripts/smoke-tests/gamdl_live_smoke.py` that uses an existing account file only (no prompts) and never sends the removed options. (Sonnet)

## Stage 3 — needs a real machine or the final release

- Redo the audit against the published 5.0 (source package compared with the tag, wheel list, `requires_dist`). Refresh every 1.4 string.
- Real downloads on macOS, Windows x64 and Linux x64: first sign-in with and without a verification code; reuse on the next run; behaviour after the sign-in expires; the busy-account message under the 2.4 lock; ALAC, Atmos and AAC; a music video (Widevine); tags and music-video folder placement compared with 4.1.3; cancel part-way (the lock is released and the account file is intact).
- Windows on ARM: does 5.x install and run (cryptography 51.x)? If so, record a 5.x exception to the 3.8.5 ceiling as a new decision.
- What the account owner sees (new device, sign-in notices). Write the help wording from that.
- Only after all of this: consider raising `maximum_tested_version` to 5.x, as its own decision.
