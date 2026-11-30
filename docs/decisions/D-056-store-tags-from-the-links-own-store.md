# D-056 — Country and store-link tags come from the link's own store

- **Date:** 2026-11-30
- **Question:** Apple's public song list gives each download its country, number of discs and iTunes track link. Which country's store is asked: always the United States store (as before), or the store in the person's link?
- **Answer:** The store in the link.
- **Rules out:** Asking the United States store first; letting the answer depend on whether the library check ran or had finished.
- **Implemented in:** `src-tauri/src/services/library_check/mod.rs` (`song_list_for_tags`), used by Step 0 in `download_queue/processing.rs`, on `next-alpha`, not merged. The United States store is asked only when the link's store gives nothing or the request fails, so no download gets fewer tags than before.
- **Issue:** #1448
- **Supersedes:** nothing
