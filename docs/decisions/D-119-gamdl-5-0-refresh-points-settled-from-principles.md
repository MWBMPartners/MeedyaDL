# D-119 — GAMDL 5.0 refresh: points settled from principles

- **Date:** 2026-12-18
- **Question:** GAMDL 5.0 was released on 18 December 2026. Which parts of MeedyaDL's unused GAMDL 5 groundwork change, and how are the open design points settled, without asking the maintainer again?
- **Answer:** Applied from the maintainer's standing principles (never lose the only good copy; when unsure change nothing; preferences become settings with the safe default; real-user safety). These are readings of those principles, not new answers from the maintainer, who can overrule any of them:
  1. GAMDL 5 stays refused (`HIGHEST_DRIVABLE_MAJOR` stays 4, D-113). Only the unused 5.x pieces are refreshed to the released 5.0.
  2. The December preview's Store wording is replaced by the released wording; new messages are added; two new kinds of failure get plain advice (Apple's offline device limit; GAMDL asking a question MeedyaDL cannot answer).
  3. `--lyrics-only` is built for 5.x only (new gate `LyricsOnlyRun`, "no" below 5.0). 3.x and 4.x still refuse a lyrics-only request, so they are unchanged.
  4. No checked file list for 5.0 is kept yet: `tools/audit-checks/check_gamdl_locks.py` refuses a list above the highest drivable major, and that rule stays. A trial made with `scripts/gamdl-lock/make_lock.py` (41 packages, 136 fingerprints, dated 19 Dec) found these gaps: no 32-bit Raspberry Pi file exists; Windows on ARM is held back by MeedyaDL's own ceiling (a Windows ARM64 file does exist on PyPI). The list is made when the highest drivable major is raised.
  5. After installing a 5.x, the install check also loads GAMDL's compiled part, so a broken install is found at install time, not at the first download.
  6. If Stage 2 is ever built (only after the maintainer's own trial, D-120): sign-in goes through GAMDL's documented Python interface, never by driving its terminal prompts; the account file lives only in MeedyaDL's own private folder, kept encrypted when no run is going, never exported, backed up or copied, and only moved when app data moves; one GAMDL 5 run at a time; PlayReady is never sent; Sign out and Forget this computer's sign-in say plainly that Apple still lists the computer.
  7. GAMDL is not forked: 5.0 carries compiled sign-in and unlocking code, and a fork would make MWBM the maintainer of an imitation of Apple's sign-in.
  8. 5.x is never the recommended version until real-machine tests pass; when offered it is an opt-in "Untested" install with a plain warning about the account.
- **Beyond the principles:** points 6 (encryption at rest of the account file, one GAMDL 5 run at a time, sign-out wording) and 7 to 8 are design choices that go further than the principles alone settle. The maintainer may overrule any of them, and they are only built if Stage 2 is approved.
- **Note for Stage 2:** the 5.x command builder sends `--lyrics-only` together with the shared options (`--no-lyrics-file`, cover, overwrite and so on). Stage 2 must settle how these combine before the lyrics follow-up runs use it. `is_gamdl_v5_lyrics_not_offered_line` has no caller yet. Nothing runs either today, because 5.x is refused.
- **Rules out:** Enabling GAMDL 5 now; changing any 3.x or 4.x command, message, category, install answer or setting; building the sign-in before D-120's trial; driving GAMDL's prompts through a fake terminal; forking GAMDL.
- **Implemented in:** `src-tauri/src/utils/process.rs`, `models/gamdl_options.rs`, `services/gamdl_service.rs`, `services/gamdl_capabilities.rs`, `services/gamdl_install/run.rs`, `.github/audits/gamdl-v5.0-audit.md`, on branch `work/b1-gamdl5-release`.
- **Issue:** #1580
- **Supersedes:** No decision record. It refines D-114 for the released 5.0.
