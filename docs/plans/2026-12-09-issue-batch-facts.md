_Plan note, 9 Dec 2026. Terminal line: still to be built; see .github/HANDOFF.md (the LATEST section) for its state. If shipped, replace this line with the commit that shipped it._

# Fact base, 9 Dec 2026 (alpha about 1.13.0-alpha.107). Condensed from three read-only audits. Full issue text: `gh issue view N -R MWBMPartners/MeedyaDL --comments`.

Also in scope but not audited: #1308 #1309 #1321 (audited, see C). User asked on 9 Dec: work on all of these, bundle sensibly, run autonomously, surface decisions early. Standing rules: Opus plans/reviews, Sonnet/Haiku build, one PR to alpha at a time (no stacking), plain English, Release-Note trailer, no force-push, never merge without being told. In this session the maintainer has said "merge when green" for earlier PRs, but has NOT said so for this batch.

## A. GAMDL / wrapper
- #1456 parent TRACKER: work done on alpha; closes after #1460 passes.
- #1460 real-machine test GAMDL 4.1.x + wrapper: NEEDS REAL MACHINE (maintainer account, Docker hosts). Includes #1213 GAMDL 3.9.1 live checks.
- #1461 smoke script: script already has 4.x section; only the live run remains (belongs to #1460). Issue text stale. CLOSE/FOLD.
- #1462 watch wrapper-v2 releases: DONE on alpha (watch-wrapper job in upstream-engine-watch.yml, `[wrapper_v2].latest_checked_release`); only runs once workflow reaches main. CLOSE.
- #1463 quick-xml advisory ignores: BLOCKED by MeedyaSuite-core moving meedya-lyrics to quick-xml 0.42. Do with next core re-pin.
- #1465, #1467 (duplicates) wrapper warning in version picker / Install recommended: DONE on alpha (ToolsTab.tsx requestInstall + test). CLOSE both.
- #1466 wrapper failure leftovers: PARTIAL. (1) no `wrapper_unreachable` category in utils/process.rs: not started; (2) notification lines exist for 3 of 4 categories, `wrapper_session_failed` line not found; (3) extra copies after terminal wrapper failure: processing.rs groups categories but unconfirmed in companions.rs. Needs real 4.1 output to be sure. M.
- #1468 Test Connection: DONE in code (WrapperVerdict), not tried on real wrapper. CLOSE or hold for #1460.
- #1469 rollback after v14 settings upgrade sends empty --wrapper-url: NOT STARTED. Maintainer comment says: add a help note (help/wrapper.md and/or release-channels.md). S.
- #1483 GAMDL 4.1.2 / any 1.x: DONE in code; real-machine part belongs to #1460; Docker-repo part is another session (D-010/D-011/D-015). Close or hold.
- #1484 four small 4.1.2 follow-ups: NOT STARTED (box title "may need" when wrapper version unreadable; flaky-test slack for `the_newer_wrapper_question_gives_up_quickly`; decision-register shape check; README index shows D-002 "Allowed"/D-006 "In force"). S.
- #1450 time -> jiff: TRACKER/deferral. Nothing to build.
- #1451 same stuck-download/retry behaviour for every service: NOT STARTED, L design; needs maintainer decisions (one rule for all services; whether stall check should kill the program; one decision place; 20-min and 1-hour limits settings vs per-service; shared wording). D-030/D-040 say "comes later".
- #1452 retry "saved anything?": DONE on alpha (per-attempt flag, test at tests.rs). CLOSE.

## B. checks / tags / repair / tracker
- #1508 TRACKER next-alpha queue: big items landed (#1526 and later). Second alpha (holding folder, #1448 S4 on) NOT built. Maintainer: close tracker?
- #1509 licence duties mirror/engine packages: NOT STARTED, needs legal advice and work in MeedyaSuite-Tools repo. Maintainer.
- #1510 follow-ups main safety fixes: PARTIAL. Done on alpha: ruleset step never deletes; VITE_SENTRY_DSN wired. NOT done: `scripts/release/release-exists.sh` not on alpha; release.yml uses `gh release view` at ~266 and ~1897; main-side items (DEV_NOTES stale nightly text, main's release.yml) can't be fixed on alpha; Sentry redaction question unsettled. S-M.
- #1512 GAMDL 3 default folder differs from Music folder: NOT STARTED. `RunFolder::folder_for_gamdl` (download_queue/run_folder.rs) sends no folder to GAMDL 3. Decision: always name the Music folder to GAMDL 3 too, and what to tell people whose files are in the other place. S code + real-machine confirmation.
- #1513 lofty FLAC damage: mostly DONE (direct lofty dep gone; shared checked save refuses the layout). Leftover: dead `write_bpm_lofty` stub in bpm_service.rs. Issue stays open until shared lib moves to newer lofty. Decision: accept limit that such FLAC files can't be tagged.
- #1514 write useful missing tags: NOT STARTED; first step is comparing core's tags.toml with what MeedyaDL writes. M.
- #1515 library check misses older templates / .app artist folders: NOT STARTED (read.rs PACKAGES list). Decision: remember written folders vs skip packages only when real. M. low-priority bug.
- #1516 retry failed saves on a later run: PARTIAL (retry counting exists in tag_save.rs; nothing replays). M. Overlaps #1524.
- #1517 shared tag saving smaller findings (8): NOT STARTED. M.
- #1518 checking follow-ups (9 bullets): NOT STARTED. L.
- #1519 no manual steps: PARTIAL (item 1 missing FFmpeg auto-install done; items 2-9 not confirmed). L.
- #1520 repair follow-ups (~20 boxes): PARTIAL; AAC "same sound twice" question needs a real machine. L.
- #1521 testing helpers: DONE on alpha (tools/real-machine/damage_watch.py etc.). CLOSE.
- #1522 real-machine checks on alpha: NEEDS REAL MACHINE (maintainer). Title still says alpha.94.
- #1523 decision register back-links + check script: NOT STARTED. Conflict: adding back-link notes edits records, against "never edit one" rule (commit 422d99b1 did add a one-line note). S-M.
- #1524 failed save can't be redone; bad log advice at metadata_tag_service.rs ~818-820 ("re-download with overwrite off..."): NOT STARTED; review comment gives exact replacement wording. S (message) + M (replay, same as #1516).
- #1525 testing helpers smaller findings: PARTIAL (items 1-2 look done; 3-5 unconfirmed; item 5 is D-107 wording). S.
- #1527 pinned core commits could vanish: NOT STARTED. alpha pins meedya-lang aaaa585a (only on core branch feature/bcp47-language-policy, must not be deleted); main/beta/rc pin 0a4654ff on no branch. Fix = get meedya-lang work into core main then repin all four branches. S-M. Needs core change.
- #1528 ARM apt mirror: DONE on alpha (#1551); main still lacks it; not yet proven by a real mirror-lag failure. Close or hold until main port.

## C. security / deps / platform / misc
- #1502 Tauri 2.13: DONE on alpha 8 Dec via #1570 (Cargo.lock tauri 2.13.0, glib 0.22.11; Dependabot alert reads fixed). Left: Linux hand-test; check tauri://localhost change vs security settings; forward-port to beta/rc/main; `@tauri-apps/cli` still pinned 2.12.2 in package.json.
- #1503 offline installer removal: DONE on alpha. CLOSE. (Unchecked: wording of written offer for mirror copies; overlaps #1509.)
- #1504 Arch Linux package: NOT STARTED (D-020 says yes). Needs Arch machine to verify. M-L.
- #1505 major package updates: NOT STARTED except dirs 7/toml 1. Bullets: sha2/aes-gcm/pbkdf2/rand/jsonwebtoken together (8 compile errors), reqwest 0.12 vs 0.13, sentry 0.46, keyring 3->4 (overlaps #1506), i18next 26, react-i18next 17, vitest 4, jsdom 29, @sentry/browser 10, commitlint 20, pixelmatch 7, typescript 6; Dependabot has no github-actions entry. Decisions: sentry privacy defaults; whether Dependabot should watch GitHub Actions. L total, each S-M.
- #1506 Linux saved keys hand test + known limits: NEEDS REAL MACHINE (GNOME, KDE, Pi OS...). Few code limits.
- #1536 security tracker: A-D done; E (#1537) built; F (#1538) done unverified; G mostly done. None on beta/rc/main. Ticking boxes + forward-port.
- #1537 checksums: built on alpha; real machines needed.
- #1538 entitlements: removed on alpha; needs signed macOS build check (#1522).
- #1539 smaller security points: partial; remaining: `npm ci --ignore-scripts` in release.yml (~line 973) can't be proven safe without a release build. Decision: allow a trial release build.
- #1543 Mac FFmpeg evermeet 410: fix on alpha (mirror-only); needs a Mac to verify.
- #1544 portable Python Windows ARM: PARTIAL (plain message); real fix = newer python-build-standalone release incl. aarch64-pc-windows-msvc + new pinned hashes for all 5 platforms (RELEASE_TAG still 20250106); needs Windows ARM. M.
- #1547 checksum follow-ups: test gap DONE; NOT done: GitHub rate-limit fallback (read BtbN checksums.sha256 / mirror SHA256SUMS via plain download URLs), GPAC pin `!=` comparisons at ~3234/3702/4079 -> use archive::check_sha256, Mac companion staging unchecked. S-M.
- #1550 keep AFD / picture-shape signals: NOT STARTED, probably N/A (MeedyaDL doesn't remux video; GAMDL muxes). Core #137 open. First slice: a doc note in docs/media-preservation-integration.md. Decision: only a "do nothing destructive" note?
- #1554 check speaker layout when converting audio: N/A today (no conversion feature). Core #138 open. Decision: close as not applicable or keep for future?
- #1555 check artwork against image rules: NOT STARTED, M. Touches cover_art_fallback.rs, best_cover_art_service.rs, processing.rs; no `image` crate; core #139 (shared image rules) open. Slice: small header-only check (format from content, pixel and byte limits) on third-party cover downloads. Decision: wait for core crate or build a local minimal check.
- #1564 .meedyameta sidecar: NOT STARTED, blocked by core #140 (reader/writer); draft spec in MeedyaMuxer repo commit 8b0ecbe. Decision: adopt alongside manifest.meedyadl or replace.
- #1308 backend "..." vs "…": NOT STARTED; about 129 lines in src-tauri/src contain `..."` (some not on-screen); ascii_ellipsis ratchet in tools/audit-checks/check_polish.py covers frontend only. M, independent.
- #1309 Linux desktop entry file types: code fix on alpha (meedyadl.desktop, meedyadl-mime.xml, Rust test); needs a real Linux package to verify.
- #1321 preservation integration docs: DONE on alpha (docs/media-preservation-integration.md, linked from README); maybe missing headings "configurable content-aware duplicate policies" and "measured capability evidence". Close or add headings.

## Constraints and context
- Real-machine only (no AI can finish): #1460 #1522 #1506 #1309(verify) #1538(verify) #1543(verify) #1544(Win ARM) #1504(Arch verify) #1537(verify) #1512(confirm) AAC repair question.
- Beta/rc/main still lack: security fixes (#1540 onward), Tauri 2.13, ARM apt fix. Forward-port is a separate decision (alpha promotion pending).
- The auto-mode classifier blocks `gh pr merge` for the plugin repo and for ruleset-file PRs; it allowed MeedyaDL PR merges when the maintainer had said to merge.
- Repo: "/Users/lance.manasse/Projects/Coding & Development/Source Code/MWBM Partners Ltd/GitHub/MeedyaSuite/MeedyaDL". Use origin/alpha. Work in git worktrees under the session scratchpad.
