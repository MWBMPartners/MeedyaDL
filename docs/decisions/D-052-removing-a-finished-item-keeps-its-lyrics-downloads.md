# D-052 — Removing a finished download while its extra lyrics are still downloading

- **Date:** 2026-11-30
- **Question:** Does removing a finished item from the queue stop its extra lyrics downloads?
- **Answer:** No: they finish. Cancel and Retry still stop them.
- **Rules out:** Stopping them because the finished row was removed.
- **Implemented in:** `download_queue/mod.rs` (`extra_lyrics_may_run`), commit `dab943e5`. Abort and adding the same link again also stop them.
- **Issue:** #1238
- **Supersedes:** nothing
