# D-115 — Checking and repair follow-ups, settled from the maintainer's principles

- **Date:** 2026-12-10
- **Question:** What should happen to files whose check was cut short, to waiting repairs when automatic repair is switched off, and to a download marked failed once its damaged files are repaired (#1518, #1519, #1520)?
- **Answer:** Applied from the principles, not a new question. A file whose check was stopped (quitting, a crash or cancelling) is checked at the next start and, if damaged, repaired: the app does the work, and a check only reads. Switching automatic repair off drops the repairs still waiting and says so, because the setting means "leave files as they are"; a swap the file library is still retrying is kept. A download that failed only because its files were damaged becomes Complete once every damaged file has been repaired. A file MeedyaDL cannot show it saved is never noted for a later check, so a later failed check can never replace it. No message asks the person to do a step.
- **Rules out:** Dropping unchecked files silently; downloading anything at the moment of cancelling; leaving a repaired download marked failed; telling the person to delete a video or run a command.
- **Limit:** Quitting while a download's files are still being listed loses them. Files of a download that failed or stopped before its check are still not checked (#1518).
- **Implemented in:** `src-tauri/src/services/download_queue/` (`checking.rs`, `repair.rs`, `repair_app.rs`). Work branch `work/b5-checking`, not merged.
- **Issue:** #1520
- **Supersedes:** nothing.
