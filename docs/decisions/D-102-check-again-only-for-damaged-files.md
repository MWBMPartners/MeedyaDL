# D-102 — Retry for a damaged file only checks it again

- **Date:** 2026-12-01
- **Question:** In the first `alpha` release, what does Retry do for a file that failed its check?
- **Answer:** It only checks the file again ("Check Again") and gives plain steps to replace it by hand. MeedyaDL never downloads a failed file again by itself. This holds until MeedyaDL can put a new copy in the right place safely (#1437 and the second release's publishing). Source: the maintainer's answer of 1 December 2026, recorded in comments on #1448, #1437 and #1508. Reason shown to the maintainer: with MeedyaDL's renames a re-download can overwrite a different healthy file, or land beside the damaged one while the app says otherwise. Applied from that answer: a finished download, and one that failed only because of its check, are never put back in the queue by Retry or by Retry without Wrapper; a download that failed or was cancelled for another reason keeps its ordinary retry after the files are checked; a damaged file the person has deleted stops being marked.
- **Rules out:** Downloading a failed file again automatically or on Retry; suggesting that overwriting be turned on to replace it; claiming where a new copy went.
- **Implemented in:** `src-tauri/src/services/download_queue/check_retry.rs`, `download_queue/mod.rs`, `commands/gamdl.rs`, `services/download_check.rs` and the queue screen, on the work branch `work/checking`, not merged.
- **Issue:** #1448, #1437, #1508
- **Supersedes:** D-067, only in its statement that Retry asks for that song again; and D-101, only in what it says about Retry downloading files: the wording "Retry" in point (1) (now "Check Again"), and points (3), (4), (5) and (6).
