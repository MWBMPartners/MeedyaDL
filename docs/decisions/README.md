# Decisions — one file each

Issue #1453 holds the first record. Search this folder before asking the owner anything. Never edit a record: a decision taken again is a new file naming the one it supersedes. Rule source: `~/.claude/CLAUDE.md`.

## The register

| No. | Date | Decision | Status |
|---|---|---|---|
| [D-001](D-001-stage-model-tier-and-effort.md) | 2026-11-18 | Model tier and effort level per stage | In force |
| [D-002](D-002-gamdl-4-1-0-not-refused.md) | 2026-11-24 | Should MeedyaDL refuse to install GAMDL 4.1.0 (put it on the refused list) | In force |
| [D-003](D-003-wrapper-url-automatic-when-empty.md) | 2026-11-24 | Should an empty 'Wrapper URL' setting mean automatic, and should the settings upgrade clea | In force |
| [D-004](D-004-warn-and-ask-when-update-needs-another-wrapper.md) | 2026-11-24 | When a GAMDL update needs a different wrapper version from the one in use, what should Mee | In force |
| [D-005](D-005-docker-build-kit-public-images-internal.md) | 2026-11-24 | For the Docker repo's Wrapper v2 1.0.0 line, may built images be published, given they con | In force |
| [D-006](D-006-docker-lines-separate-latest-stays-0-0-2.md) | 2026-11-24 | Should the 0.0.2 and 1.0.0 Docker lines be kept separate, with 'latest' left on 0.0.2 | In force |
| [D-007](D-007-restore-saved-wrapper-sign-in-before-downloads-only.md) | 2026-11-24 | May MeedyaDL's checks ask the wrapper to restore its saved sign-in | In force |
| [D-008](D-008-no-upstream-request-about-wrapper-errors.md) | 2026-11-24 | Should a request be posted to GAMDL asking it to show wrapper problems even when technical | In force |
| [D-009](D-009-pr-1455-own-fix-instead.md) | 2026-11-24 | How should outside pull request #1455 (removes two advisory ignores from `src-tauri/deny.t | Chosen, not yet carried out |
| [D-010](D-010-build-kit-moves-to-wrapper-1-0-1.md) | 2026-11-26 | Should our Docker build kit move from Wrapper v2 1.0.0 to 1.0.1 | Carried out in the Docker repo's pull request #12 (not merged) |
| [D-011](D-011-build-kit-warns-on-unknown-apple-file.md) | 2026-11-26 | When the Apple app file given to the kit's build has a different whole-file fingerprint from the known one, what should happen | Carried out in the Docker repo's pull request #12 (not merged) |
| [D-012](D-012-gamdl-4-1-0-and-4-1-1-not-refused.md) | 2026-11-26 | Should MeedyaDL label GAMDL 4.1.0 and 4.1.1 as having a known problem and refuse new installs, because they cannot use wrapper 1.0.1 | In force |
| [D-013](D-013-pr-1481-is-the-combined-pr.md) | 2026-11-27 | What should happen to pull request #1481, opened as a small security fix but now carrying all of work-in-progress | Superseded by D-017 |
| [D-014](D-014-push-once-reviews-are-clean.md) | 2026-11-27 | When this round's build and reviews pass, should the work branches be pushed | Partly superseded by D-015; MeedyaDL part carried out |
| [D-015](D-015-build-kit-belongs-to-the-docker-repo-session.md) | 2026-11-27 | Two sessions were changing the Docker build kit repository at once: which one looks after it | In force |
| [D-016](D-016-push-after-opus-review-while-codex-unavailable.md) | 2026-11-27 | Codex reached its usage limit before checking the last fixes: wait for it, or push after the Opus review alone | In force |
| [D-017](D-017-one-combined-pr-per-branch-then-merge.md) | 2026-11-30 | How should the ten open pull requests be dealt with | In force |
| [D-018](D-018-include-1494-and-close-originals.md) | 2026-11-30 | Include the late pull request #1494, and close the originals | In force |
| [D-019](D-019-tauri-2-13-waits-seven-days.md) | 2026-11-30 | When should the Tauri 2.13 update be taken | In force |
| [D-020](D-020-publish-arch-package-with-in-app-updates.md) | 2026-11-30 | Should an Arch Linux package be published | In force |
| [D-021](D-021-only-dirs-and-toml-from-the-major-updates.md) | 2026-11-30 | Which major package updates go into #1495 | In force |
| [D-022](D-022-linux-key-fix-ships-in-1495-and-is-tested-on-alpha.md) | 2026-11-30 | Where the Linux saved-keys fix goes | In force |
| [D-023](D-023-pr-1493-closed-not-merged.md) | 2026-11-30 | Should pull request #1493 (a build-tools update already on `main`) be merged | Carried out |
| [D-024](D-024-hold-automatic-update-1507.md) | 2026-11-30 | Hold the automatic package update #1507 for later | Could not be applied |
| [D-025](D-025-dismiss-glib-alert-until-tauri-2-13.md) | 2026-11-30 | The `glib` security alert until Tauri 2.13 | In force |
| [D-026](D-026-linux-key-file-readable-only-by-the-user.md) | 2026-11-30 | How the Linux key file is protected | Chosen, not yet carried out |
| [D-027](D-027-when-the-linux-key-file-is-used.md) | 2026-11-30 | When MeedyaDL starts using the Linux key file | Chosen, not yet carried out |
| [D-028](D-028-move-keys-into-a-keyring-that-appears.md) | 2026-11-30 | What happens to the key file when a keyring appears later | Chosen, not yet carried out |
| [D-029](D-029-gamdl-4-1-0-to-4-1-2-not-refused-for-the-hang.md) | 2026-11-30 | Refuse GAMDL 4.1.0 to 4.1.2 for the wrapper-download hang | In force |
| [D-030](D-030-next-alpha-pull-request-holds-smaller-items.md) | 2026-11-30 | The contents of the next `alpha` pull request | Partly superseded by D-040 |
| [D-031](D-031-remove-the-offline-installer.md) | 2026-11-30 | The offline installer | Carried out on a work branch (not merged) |
| [D-032](D-032-usage-statistics-design-first.md) | 2026-11-30 | Usage statistics: implement, design first | Chosen, not yet carried out |
| [D-033](D-033-main-safety-check-fixes-own-pull-request.md) | 2026-11-30 | How the `main` safety-check fixes land | Chosen, not yet carried out |
| [D-034](D-034-temporary-subtitle-files-stay-behind-in-folder-merge.md) | 2026-11-30 | Temporary subtitle files in a legacy-folder merge | Carried out on a work branch (not merged) |
| [D-035](D-035-keep-system-only-behaviour-and-correct-the-help.md) | 2026-11-30 | "System only" notifications when the computer blocks them | Carried out on a work branch (not merged) |
| [D-036](D-036-send-metadata-language-keep-the-safety-check.md) | 2026-11-30 | Metadata language on album detail requests | Carried out on a work branch (not merged) |
| [D-037](D-037-label-embedded-subtitles-with-language-and-purpose.md) | 2026-11-30 | Language and purpose labels for embedded subtitles | Carried out on a work branch (not merged) |
| [D-038](D-038-help-note-for-wrapper-address-after-rollback.md) | 2026-11-30 | Going back to an older MeedyaDL after the Wrapper URL became automatic | Carried out on a work branch (not merged) |
| [D-039](D-039-tag-names-from-the-meedyasuite-library.md) | 2026-11-30 | Which tag names are used, and where the master list lives | Chosen, not yet carried out |
| [D-040](D-040-1448-and-1437-go-into-the-next-alpha-pull-request.md) | 2026-11-30 | Staging downloads (#1448) and the second-copy fault (#1437) join the next `alpha` pull request | Partly superseded by D-047 |
| [D-041](D-041-ruleset-step-never-deletes.md) | 2026-11-30 | The step that applies branch protection rules never deletes one | Chosen, not yet merged |
| [D-042](D-042-main-claude-md-false-statements-may-be-corrected.md) | 2026-11-30 | False statements in `main`'s project instructions | Carried out on a work branch (not merged) |
| [D-043](D-043-always-commit-and-push-finished-work.md) | 2026-11-30 | Committing and pushing finished work | In force |
| [D-044](D-044-one-real-machine-test-on-1460.md) | 2026-11-30 | Real-machine checks for #1457, #1458 and #1213 | In force |
| [D-045](D-045-carry-the-linux-update-fix-to-the-other-channels.md) | 2026-11-30 | The Linux in-app update fix on the other branches | Chosen, not yet carried out |
| [D-046](D-046-usage-statistics-design-answers.md) | 2026-11-30 | Usage statistics: where they go, the ID, and asking first | Chosen, not yet carried out |
| [D-047](D-047-only-the-first-four-steps-of-1448.md) | 2026-11-30 | Only the first four steps of #1448 go into this pull request | In force again (see D-099); carried out on a work branch (not merged) |
| [D-048](D-048-failed-download-keeps-cancelled-discards.md) | 2026-11-30 | Finished songs of a failed or cancelled download | Chosen, not yet carried out |
| [D-049](D-049-existing-album-folder-keeps-its-name.md) | 2026-11-30 | An existing album folder is used under its existing name | Carried out on a work branch (not merged) |
| [D-050](D-050-cloud-only-files-are-never-opened.md) | 2026-11-30 | Files that are only in the cloud | Partly superseded by D-075 |
| [D-051](D-051-1437-fixed-through-the-library-check.md) | 2026-11-30 | How the second-copy fault is fixed while the holding folder does not exist yet | Carried out on a work branch (not merged) |
| [D-052](D-052-removing-a-finished-item-keeps-its-lyrics-downloads.md) | 2026-11-30 | Removing a finished download while its extra lyrics are still downloading | Carried out on a work branch (not merged) |
| [D-053](D-053-embedded-subtitle-purpose-for-lyrics-is-lyrics.md) | 2026-11-30 | The purpose recorded for embedded song lyrics | Carried out on a work branch (not merged) |
| [D-054](D-054-main-audio-track-by-the-language-policy.md) | 2026-11-30 | Which audio track counts as the main one | Carried out on a work branch (not merged) |
| [D-055](D-055-cancel-on-the-key-file-question-asks-again.md) | 2026-11-30 | Pressing Cancel on the question about saving keys in a file | Carried out on a work branch (not merged) |
| [D-056](D-056-store-tags-from-the-links-own-store.md) | 2026-11-30 | Country and store-link tags come from the link's own store | Carried out on a work branch (not merged) |
| [D-057](D-057-old-tag-names-move-to-new-names.md) | 2026-11-30 | Old tag names are moved to the new names | Carried out on a work branch (not merged) |
| [D-058](D-058-tags-in-the-same-alpha-merge.md) | 2026-11-30 | The tag work joins the same `alpha` merge, which waits for the library change | Partly superseded by D-067 |
| [D-059](D-059-download-only-missing-refreshes-tags.md) | 2026-11-30 | Download only what is missing may refresh the tags of songs already there | Carried out on a work branch (not merged) |
| [D-060](D-060-safe-saving-first-answer.md) | 2026-11-30 | Saving tag changes: copy, check, replace, with hard-linked files saved in place | Partly superseded by D-062, D-063 |
| [D-061](D-061-shared-tag-names.md) | 2026-11-30 | How the shared tag names are made up | Partly carried out on a work branch (not merged) |
| [D-062](D-062-save-results-one-by-one.md) | 2026-11-30 | Fingerprint, loudness and link results are saved one by one | Partly superseded by D-063; the rest carried out on a work branch (not merged) |
| [D-063](D-063-no-file-edited-in-place.md) | 2026-11-30 | No file is edited in place and no backup copy is made | Carried out on a work branch for changes to existing files (not merged) |
| [D-064](D-064-writing-new-files.md) | 2026-11-30 | How new files are written and published | Partly superseded by D-088 |
| [D-065](D-065-checking-downloaded-files.md) | 2026-11-30 | How deeply files are checked, and what happens when a check cannot run | Partly carried out on a work branch (not merged) |
| [D-066](D-066-holding-folder-steps-in-this-release.md) | 2026-11-30 | The file-moving steps of #1448 come into this `alpha` release | Superseded by D-067 (see D-099) |
| [D-067](D-067-two-alpha-releases.md) | 2026-11-30 | Two `alpha` releases: warn-only checking first, the holding folder second | Partly superseded by D-102, D-103; the rest partly carried out on a work branch (not merged) |
| [D-068](D-068-replaced-files-held-30-days.md) | 2026-11-30 | A file replaced by Overwrite is held 30 days, then sent to the Trash | Partly superseded by D-077, D-078, D-079 |
| [D-069](D-069-fixed-writing-rules-and-settings.md) | 2026-11-30 | Which writing rules are fixed, what they cover, and what people can change | Partly superseded by D-089; carried out on a work branch for changes to existing files (not merged) |
| [D-070](D-070-drives-with-limits.md) | 2026-11-30 | Drives and saves with limits: carry on with a warning where it is safe | Partly superseded by D-076, D-080; carried out on a work branch (not merged) |
| [D-071](D-071-clean-up-of-temporary-files.md) | 2026-11-30 | What the clean-up of temporary files may delete | Carried out on a work branch (not merged) |
| [D-072](D-072-replaced-cover-picture-held.md) | 2026-11-30 | A replaced cover picture is held 30 days | Partly superseded by D-073, D-074 |
| [D-073](D-073-first-release-replaces-cover-pictures.md) | 2026-11-30 | In the first `alpha` release, cover pictures are replaced as now | Partly superseded by D-074 |
| [D-074](D-074-cover-pictures-while-holding-is-off.md) | 2026-11-30 | While the holding folder is off, cover pictures are replaced without being held | Chosen, not yet carried out |
| [D-075](D-075-cloud-only-files-setting.md) | 2026-11-30 | Opening or replacing cloud-only files becomes a setting, off by default | Chosen, not yet carried out |
| [D-076](D-076-hard-links-need-file-locks.md) | 2026-11-30 | A file with several names on a drive that cannot lock files is left unchanged | Carried out on a work branch (not merged) |
| [D-077](D-077-hold-on-another-drive.md) | 2026-11-30 | When holding needs another drive, the old file is copied there and confirmed first | Chosen, not yet carried out |
| [D-078](D-078-delete-held-only-after-confirming.md) | 2026-11-30 | Without a Trash, a held file is deleted only after the new file is confirmed | Chosen, not yet carried out |
| [D-079](D-079-any-hold-period.md) | 2026-11-30 | The hold period may be any value, including zero | Chosen, not yet carried out |
| [D-080](D-080-no-counts-and-no-locks.md) | 2026-11-30 | A drive that can neither count a file's names nor lock files: files are left unchanged | Carried out on a work branch (not merged) |
| [D-081](D-081-weak-drive-rules-only-stricter.md) | 2026-11-30 | The name-count and file-lock rules may only be made stricter | Chosen, not yet carried out |
| [D-082](D-082-hold-just-outside-synced-folder.md) | 2026-11-30 | A library in a synced folder: replaced files are held just outside it | Chosen, not yet carried out |
| [D-083](D-083-windows-junctions.md) | 2026-11-30 | A Windows junction at a new file's final name is left alone | Chosen, not yet carried out |
| [D-084](D-084-replaced-shortcut-held.md) | 2026-11-30 | A shortcut replaced by an overwrite is held 30 days | Chosen, not yet carried out |
| [D-085](D-085-number-free-for-all-names.md) | 2026-11-30 | A numbered name must be free for the song and all its side files | Chosen, not yet carried out |
| [D-086](D-086-number-whole-set-for-side-clash.md) | 2026-11-30 | A taken side-file name numbers the whole set | Chosen, not yet carried out |
| [D-087](D-087-later-side-file.md) | 2026-11-30 | A side file added later replaces another only when overwriting is on | Chosen, not yet carried out |
| [D-088](D-088-discard-true-duplicates.md) | 2026-11-30 | With overwriting off, a true duplicate is discarded and reported | Chosen, not yet carried out |
| [D-089](D-089-requested-deletions.md) | 2026-11-30 | Deletions the person asks for are allowed | Chosen, not yet carried out |
| [D-090](D-090-unchecked-gets-real-name.md) | 2026-11-30 | A new file whose check could not run gets its real name | Chosen, not yet carried out |
| [D-091](D-091-numbered-file-replaces-on-passing.md) | 2026-11-30 | A numbered file that later passes its check replaces the original | Chosen, not yet carried out |
| [D-092](D-092-lowered-checks.md) | 2026-11-30 | Checking may be lowered or switched off, but then counts as not fully checked | Partly carried out on a work branch (not merged) |
| [D-093](D-093-byte-comparison-for-tag-edits.md) | 2026-11-30 | Tag changes are checked by comparing the audio and video data byte for byte | Chosen, not yet carried out |
| [D-094](D-094-gap-wording-accepted.md) | 2026-11-30 | The standard's remaining unconfirmed wording is accepted | Chosen, not yet carried out |
| [D-095](D-095-edge-cases-from-principles.md) | 2026-11-30 | Edge cases are settled from the maintainer's stated principles | In force |
| [D-096](D-096-file-writing-standard-frozen.md) | 2026-11-30 | The file-writing standard is frozen after the current update | In force |
| [D-097](D-097-first-alpha-still-waits.md) | 2026-11-30 | The first `alpha` release still waits for tag changes, safe saving and warn-only checking | In force |
| [D-098](D-098-ask-well-and-design-for-real-users.md) | 2026-11-30 | Ask well, and design for real users, on every AI tool | In force |
| [D-099](D-099-status-notes-of-d047-d060-d062-d066.md) | 2026-11-30 | How the status notes of D-047, D-060, D-062 and D-066 are to be read | In force |
| [D-100](D-100-tag-adoption-applied-from-principles.md) | 2026-11-30 | The points settled from principles while adopting the shared tag list and safe saving | Point 3 superseded by D-110; the rest carried out on a work branch (not merged) |
| [D-101](D-101-download-checking-applied-from-principles.md) | 2026-12-01 | The points settled from principles while building warn-only checking of downloads | Partly superseded by D-102, D-103; the rest carried out on a work branch (not merged) |
| [D-102](D-102-check-again-only-for-damaged-files.md) | 2026-12-01 | What Retry does for a damaged file in the first release | Superseded by D-103 |
| [D-103](D-103-automatic-repair-of-damaged-downloads.md) | 2026-12-01 | MeedyaDL repairs a damaged download by itself (no manual steps for the person), and the first `alpha` release waits for it | Partly superseded by D-104; the rest carried out on a work branch (not merged) |
| [D-104](D-104-aac-repair-by-comparing-the-sound.md) | 2026-12-01 | A damaged AAC song is repaired when the new copy's sound matches | Partly superseded by D-105; the rest carried out on a work branch (not merged) |
| [D-105](D-105-aac-confirmed-only-by-real-sound.md) | 2026-12-01 | An AAC kind is confirmed only by matching real sound | Carried out on a work branch (not merged) |
| [D-106](D-106-stop-rules.md) | 2026-11-30 | When work stops: a review is clean when no serious problem remains; no endless rounds | In force |
| [D-107](D-107-build-the-three-testing-helpers.md) | 2026-12-01 | Build the three helpers for the real-machine checks | Carried out on a work branch (not merged) |
| [D-108](D-108-real-machine-checks-after-the-alpha-is-published.md) | 2026-12-01 | The real-machine checks run on the published alpha build; the alpha pull request may be opened (not merged) | In force |
| [D-109](D-109-settled-on-9-december-from-principles.md) | 2026-12-09 | The points settled on 9 December 2026 from the maintainer's principles (one is the maintainer's own: #1512) | In force |
| [D-110](D-110-failed-saves-are-redone-from-a-stored-change.md) | 2026-12-09 | A failed save is redone from a stored change, on later runs and when the folders change | Carried out on a work branch (not merged) |
| [D-111](D-111-library-check-looks-wider-and-skips-only-real-packages.md) | 2026-12-10 | The library check skips only real packages, and looks everywhere for a song it did not find | Carried out on a work branch (not merged) |
| [D-112](D-112-gamdl-5-sign-in-in-meedyadls-own-box.md) | 2026-12-10 | GAMDL 5 sign-in: MeedyaDL shows its own box and hands the answers to GAMDL; password never stored or logged; no terminal window | Chosen, not yet carried out |
| [D-113](D-113-gamdl-5-offered-only-after-release-and-reaudit.md) | 2026-12-10 | Whether to offer GAMDL 5 is decided after 5.0 is released and audited again; nothing offers it before then | In force |
| [D-114](D-114-gamdl-5-pieces-built-now-unused.md) | 2026-12-10 | Build the GAMDL 5 command and error pieces now, unused while GAMDL 5 is refused | In force |
| [D-115](D-115-checking-follow-ups-applied-from-principles.md) | 2026-12-10 | Files whose check was cut short, waiting repairs when repair is off, and a failed download once repaired | In force |
| [D-116](D-116-a-stuck-run-with-nothing-left-to-do-is-marked-complete.md) | 2026-12-10 | A stuck download whose finishing work had already ended is marked complete, not downloaded again | Carried out on a work branch (not merged) |
| [D-117](D-117-gamdl-is-installed-from-checked-file-lists.md) | 2026-12-10 | GAMDL is installed from checked file lists; a version with no list is never installed unchecked without asking | Carried out on a work branch (not merged) |
| [D-118](D-118-builds-read-meedyasuite-core-with-a-read-only-key.md) | 2026-12-18 | Builds read the private MeedyaSuite-core library with a read-only key (secret `MEEDYASUITE_CORE_READ_TOKEN`) | Carried out on a work branch (not merged) |
| [D-119](D-119-gamdl-5-0-refresh-points-settled-from-principles.md) | 2026-12-18 | GAMDL 5.0 refresh: the unused 5.x pieces follow the released 5.0; open design points settled from principles | Carried out on a work branch (not merged) |
| [D-120](D-120-gamdl-5-owner-tries-it-by-hand-first.md) | 2026-12-18 | GAMDL 5: the owner tries it by hand first, then decides on building the sign-in | In force |
| [D-121](D-121-gamdl-5-stuck-run-ended-after-the-existing-hour.md) | 2026-12-18 | On GAMDL 5 only, a stuck run is ended after the existing one-hour limit | In force |
| [D-122](D-122-delete-dormant-channel-workflows-from-beta-and-release-candidate.md) | 2026-12-18 | Delete the dormant nightly, weekly and monthly workflow files from beta and release-candidate | Carried out in pull requests #1596 and #1597 (not merged) |
| [D-123](D-123-history-mirrors-the-queue-for-failed-file-checks.md) | 2026-12-21 | History shows a download that fails its file check as failed | In force |
| [D-124](D-124-macos-progress-pill-menu-bar-first.md) | 2026-12-21 | The Mac live progress display starts as a menu-bar figure, then a small window | In force |
| [D-125](D-125-captions-creation-lives-in-core-muxer-used-if-installed.md) | 2026-12-21 | CEA-608/708 caption creation belongs in MeedyaSuite-core; MeedyaMuxer is used if installed | In force |
| [D-126](D-126-tools-mirror-signing-key-with-attestation-fallback.md) | 2026-12-21 | The tools mirror is signed with our own key, with GitHub attestations as a fallback | In force |
| [D-127](D-127-spotify-uses-the-existing-silence-limit.md) | 2026-12-21 | Spotify downloads reuse the existing silence limit setting | In force |
| [D-128](D-128-spotify-addon-own-environment-and-checked-lists.md) | 2026-12-21 | Spotify's add-on gets its own Python environment and a checked file list | In force |
| [D-135](D-135-gamdl-put-back-to-checked-after-votify-moves-out.md) | 2026-12-21 | After votify moves out of the shared Python, GAMDL is put back to "checked" automatically | In force |
| [D-129](D-129-remove-spotify-cover-art-branch-add-apple-music-fallback.md) | 2026-12-21 | Remove the unreachable Spotify cover-art branch; fall back to Apple Music, then MusicBrainz | In force |
| [D-130](D-130-loudness-tags-for-mkv-and-mka.md) | 2026-12-21 | Loudness tags are saved into MKV and MKA files | In force |
| [D-131](D-131-usage-statistics-design-document-first.md) | 2026-12-21 | Anonymous usage statistics: draft one design document before building | In force |
| [D-132](D-132-keep-the-unused-commands-as-reserved.md) | 2026-12-21 | Keep the seven unused backend commands; mark them reserved for future use | In force |
| [D-133](D-133-weekly-workflow-drift-report-easy-to-disable.md) | 2026-12-21 | A weekly report of workflow-file differences between branches, easy to switch off | In force |
| [D-134](D-134-one-pull-request-for-the-enhancement-work.md) | 2026-12-21 | All the enhancement work goes into a single pull request to alpha | In force |
| [D-136](D-136-loudness-tags-only-into-matroska-files-ffmpeg-made.md) | 2026-12-21 | Loudness tags are written only into Matroska files that FFmpeg itself made | In force |
| [D-137](D-137-usage-statistics-event-list-and-retention.md) | 2026-12-21 | Usage statistics: the event list and how long reports are kept | In force (not built; waits for the server address) |
| [D-138](D-138-arch-package-published-with-alpha-builds-only.md) | 2026-12-21 | The Arch Linux package is published with alpha builds only until tested on a real Arch machine | In force (built; not run on Arch or in a real release) |
| [D-139](D-139-single-song-links-change-only-their-own-song.md) | 2026-12-21 | A single-song link changes only its own song | In force |
| [D-140](D-140-the-manifest-records-what-each-enrichment-stage-did.md) | 2026-12-21 | The manifest records what each enrichment step did, per file | In force |
| [D-141](D-141-tools-mirror-signs-itself-and-the-app-checks-the-signature.md) | 2026-12-21 | Tools mirror: it signs itself on publish; the app checks the signature | In force (not built; needs the owner's key) |
| [D-142](D-142-fill-gaps-finishes-missing-steps-without-downloading.md) | 2026-12-21 | Fill gaps finishes an album's missing steps without downloading | In force |
| [D-143](D-143-the-tidying-up-task-is-split-in-small-proved-moves.md) | 2026-12-21 | The tidying-up task is split in small moves, each proved unchanged | In force |
| [D-144](D-144-cover-fallback-barcode-first-own-cover-saved-first.md) | 2026-12-21 | Cover art fallback (#1621): how is the album found, and is the service's own cover saved first? | In force (not built) |
| [D-145](D-145-menu-bar-progress-phase-one-applied-from-principles.md) | 2026-12-21 | Menu-bar progress phase 1 (#1603): what is built and how? | In force (not built) |
| [D-146](D-146-holding-folder-failed-songs-kept-and-album-loudness-measured.md) | 2026-12-21 | Holding folder (#1448): what happens to a song that fails its check and cannot be repaired, and to album loudness? | In force (not built) |
| [D-150](D-150-menu-bar-figure-is-built-by-the-backend-in-the-chosen-language.md) | 2026-12-21 | Menu-bar figure (#1603 step A): who builds the text, and in which language? | In force |
| [D-151](D-151-one-tray-icon-and-only-the-main-window-closing-quits.md) | 2026-12-21 | Tray icon and window close (#1603): one icon, and only the main window quits the app | In force |
| [D-152](D-152-the-progress-panel-is-a-plain-rectangle-fed-by-the-backend.md) | 2026-12-21 | Progress panel (#1603 step B): how the window is built and fed | In force |
| [D-153](D-153-moved-steps-are-marked-so-the-source-text-tests-read-them-in-place.md) | 2026-12-21 | Moved enrichment steps carry marks so the source-text tests read them in place | In force |
| [D-154](D-154-moved-steps-take-one-shared-values-argument-and-may-be-plain-functions.md) | 2026-12-21 | Moved enrichment steps take one shared-values argument, may be plain functions, and hand values back | In force |
| [D-155](D-155-replaced-files-can-be-kept-hidden-without-the-staging-route.md) | 2026-12-21 | Replaced cover pictures and lyrics files can be kept in the hidden folder before the new download route exists | In force |
| [D-156](D-156-rewritten-links-are-not-single-song-links.md) | 2026-12-21 | Links the app rewrote into per-song links are not single-song links | In force |

## Forward links

Records are never edited, so where a later record replaces part of an earlier one, the link forward is kept here. `tools/audit-checks/check_decision_register.py` reads this section (#1523).

- D-101 is replaced in part by D-102 (Retry, and points 3 to 6) and by D-103 (points 1 and 7).
- D-102 is replaced by D-103 (point 2 of what was applied from principles).
- D-103 is replaced in part by D-104 (the way an AAC copy is accepted).
- D-104 is replaced in part by D-105 (how many packets must match).
- D-067 is replaced in part by D-102 and D-103 (what Retry does for a damaged file).
- D-100 is replaced in part by D-109 (point 3 of its answer: a failed save is tried again on its own, on a file unchanged since).
- D-107 note: the approval it records was passed on by an assistant; the maintainer's own words in chat on 1 December 2026 were "Then build the testing helpers in 1521" (#1525).
- D-100 is also replaced in part by D-110 (point 3: a failed save is redone from a stored change).
- D-130 is built as described, with the extra rule in D-136 (only files FFmpeg made are rewritten).
- D-139 is added to by D-156 (links rewritten by duplicate detection are not single-song links).
- D-145 note (21 Dec 2026): the menu-bar figure and the small panel are built (D-150, D-151, D-152; `services/live_progress.rs`, `services/live_progress_panel.rs`), though never run on a real Mac; the "Implemented in: Not built" line in D-145 is out of date.
- D-146 note (21 Dec 2026): the plan-executor and the kept-failed-songs list are built (`staging/publish`, `staging/failed_keep`) but not wired into any download yet; the "Implemented in: Not built" line above is out of date for those two parts, and the rest of D-146 is unchanged.
