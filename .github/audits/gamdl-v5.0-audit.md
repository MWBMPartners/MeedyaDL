<!-- Copyright (c) 2024-2026 MeedyaSuite. MIT licence. -->
# GAMDL 5.0 (released) Audit — 18 Dec 2026

**Verdict: GAMDL 5.0 stays refused. It is not enabled now. If it is ever offered, it will be opt-in only, never the recommended version, and only after the maintainer's own trial by hand (D-120) and real-machine checks. Nothing a person uses changes in this round: the unused 5.x pieces were refreshed to match the real release.**

**This is a reading of source code and package lists. Nothing was installed, built or run.** Source read: glomatico/gamdl tag `v5.0` (commit `cf456c1`, published 18 Dec 2026, 16:55 UTC), compared with tag `v4.1.3` (26 commits, 135 files); PyPI's data for `gamdl` 5.0. It replaces the December preview audit (`.github/audits/gamdl-v5.0-preview-audit.md`) wherever the two differ.

Plain words used below. **Apple Account sign-in:** GAMDL 5 signs in to the person's own Apple Account with their email, password and, when Apple asks, a verification code, and keeps the result in a file. **Account file:** that file (`apple-auth.json`); it holds a long-lived sign-in and a device identity, so it is as sensitive as a password. **Fallback unlocking:** Widevine or PlayReady, used for web-format AAC and music videos.

## What the release is

- Version `5.0` (two parts). It is on PyPI, marked "Beta". The tag is the same commit as the branch head. There is no 5.0.x yet, and the GitHub release has no attached files.
- Files on PyPI: macOS (one file for both Apple chips and Intel), Linux x64, Linux 64-bit ARM, Windows x64, Windows ARM64, and the source. **No 32-bit Raspberry Pi file** (as on 4.x). **A Windows ARM64 file exists** (so MeedyaDL's own hold on Windows ARM, not a missing file, is what keeps it out until a real-machine test).
- Needs Python 3.10 or newer. Its sign-in and unlocking code is compiled (`gamdl._native`, written in Rust and C++), so building it from source needs a compiler; MeedyaDL installs the ready-made files only.
- The wrapper is gone for good: no wrapper address options, no cookies option, no manual token. Sign-in is the Apple Account only.

## Differences from the December preview audit

1. **It is released**, on PyPI, with the expected files. The preview's "not on PyPI, branch moving" no longer holds.
2. **`--lyrics-only` exists** (and its older spelling `--synced-lyrics-only`) on `rip`. It fetches only a song's lyrics file: no audio, no unlocking, songs only. It still needs the sign-in. The preview said every other `rip` option was unchanged; that is no longer true. MeedyaDL now builds it for 5.x only.
3. **The wording of a Store refusal changed.** The preview said "Store declined the request". The release says "Store <what> request declined (" or "request failed (" with small numbers, for four requests: music token, license, playback lease and playback metadata. When Apple reports a device limit it adds "Apple reported an offline device limit. Check your authorizations in Apple Music."
4. **About a dozen new messages**: the saved Store profile, identity, hardware binding, account identifier, machine header, playback identity, playback proof, playback packet, the FairPlay certificate and licence, and "FairPlay key rotation is not supported".
5. **Signing in needs a real terminal on both input and output.** The preview only said input. A program that captures GAMDL's output (as MeedyaDL does) cannot answer the sign-in prompts, and `gamdl auth` cannot sign in with `--no-config`. Any other question GAMDL asks (choosing a stream, for one) fails the same way, so MeedyaDL now treats it as its own kind of failure.
6. **The bundled Apple sign-in library is v0.1.5**, not 0.1.3; the unlocking library (Kotone 0.2.0) is unchanged.
7. **Music-video details now come only from Apple's own playback answer** (the iTunes look-up was removed), so music-video tags and folder placement may differ. Not tried.
8. **The account file is better described:** written safely in one step with owner-only permissions; its folder is made owner-only only when GAMDL creates it; a second run on the same file is refused at once ("Another process is using this Apple Account device."). GAMDL does not encrypt it, uses no system key store, and sets no explicit permissions on Windows (where the user's own app-data folder is already private to them).
9. **Unchanged, as the preview said:** the `rip` command and its output lines (the three output files have no change at all), the storefront and language options, `--no-config`, the need for Python 3.10 or newer, no 32-bit Pi file, `cryptography` with no upper limit, the `widevine` and `playready` extras.

## Security and account risks, in plain words

1. **It signs in as if it were Apple's own Android Music app** (and uses Mac and TestFlight settings), through a third-party library whose own notices say parts were "adapted" from other projects and use "recovered" protocol formulas. Apple may see a new device, send verification codes to the person's other devices, and could treat the account as misused. The risk falls on the person. Whether this fits Apple's terms is the maintainer's question (D-113), not an assistant's.
2. **The password would pass through MeedyaDL** if MeedyaDL ever shows its own sign-in box. It would never be stored or logged (design in the 18 December plan, D-119).
3. **The account file is a long-lived sign-in plus a device identity**, saved unencrypted by GAMDL. MeedyaDL's design would keep it in its own private folder and encrypted when no download is running.
4. **Signing out locally does not end the sign-in at Apple.** Apple would still list the computer until the person removes it.
5. **Apple limits how many devices an account may have** (the new "offline device limit" message). A discarded account file can count as a new device, so it must never be thrown away or copied casually.
6. **New compiled code handles the password**, and the ready-made files cannot be rebuilt from source here to compare. MeedyaDL's checked file list pins the exact files, so a file swapped after the list was made is refused; nothing protects against the upstream project itself.
7. **First releases of a GAMDL major have had serious faults** (4.0.0 and 4.0.1 were both refused). 5.0 is a few hours old, marked "Beta", and has no 5.0.x yet.
8. **No telemetry and no non-Apple address** was found in the Python source or in the compiled file's text (hosts seen: Apple's sign-in, store and bag servers only).
9. **Licences in the files:** GAMDL, the sign-in library and Kotone are MIT; Mbed TLS (Apache-2.0), nlohmann/json (MIT) and libplist (LGPL-2.1 or newer, statically linked on Linux and Windows, with source and relinking instructions in the source package). MeedyaDL installs from PyPI and does not pass the files on. Notice rows would be needed if 5.x were ever offered.

## What MeedyaDL did with this (all unused while 5.x is refused)

- Error lists and sorting follow the released wording; new advice for the offline device limit and for "GAMDL asked a question MeedyaDL cannot answer"; lyrics-only "not offered" lines are told apart from failures.
- New gate `LyricsOnlyRun` (5.0 and later; "no" below 5.0). The 5.x command builder sends `--lyrics-only`; 3.x and 4.x still refuse a lyrics-only request.
- The option-list test is refreshed from `cli/options.py` at `v5.0` (the only change from the preview list is `--lyrics-only`).
- The install check on 5.x also loads GAMDL's compiled part, so a broken install is found at install time.
- **No checked file list for 5.0 is kept yet.** MeedyaDL's own check (`tools/audit-checks/check_gamdl_locks.py`) refuses a list for a version above the highest one MeedyaDL can drive (4), and that rule is kept. A trial run with `scripts/gamdl-lock/make_lock.py` (extra `widevine`, dated 19 Dec because 5.0 came out on 18 Dec) found 41 packages and 136 fingerprints, for macOS, Windows x64, Linux x64 and Linux ARM64 on Python 3.10 to 3.14. Gaps: no 32-bit Pi file exists; Windows on ARM is held by MeedyaDL's own ceiling (a Windows ARM64 file does exist). The list is made when the highest drivable version is raised; it is cheap to remake then, with a repeatable date. No checked install has run on a real machine yet (#1582).
- The golden files for 3.x and 4.x are unchanged.

## Not checked (needs a real account and machines)

Whether sign-in and playback work on a real account; how long a saved sign-in lasts; how often codes are asked; what Apple shows the account owner; the exact text of the new "unsupported protection format" check; exit codes (no change seen, not re-read); music-video tags and folder placement; ALAC, Atmos, AAC and music videos; the wheel's native internals; Windows ARM install; the 5.0 list installed for real.

## Recommendation

**Not now; later, opt-in only; never the recommended version until real tests pass.** Not now because nothing has been run on a real account, the release is hours old, and the account risk needs the maintainer's own look at what Apple shows (D-120). Later means after that trial, a 5.0.x release and real-machine checks: then offer it the way 4.x is offered, as an "Untested" install chosen on purpose in Settings > Tools from the checked list, with a plain warning about the account before the first sign-in. 3.9.1 stays the recommended version. Do not fork GAMDL.
