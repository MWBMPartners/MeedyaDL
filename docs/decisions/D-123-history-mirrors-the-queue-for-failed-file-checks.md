# D-123 — History shows a download that fails its file check as failed

- **Date:** 2026-12-21
- **Question:** Should a download that fails its file check be written to History as a success (as today) or as failed?
- **Answer:** Settled by the assistant from the owner's principles (not asked): History mirrors the queue, as D-115 already does for the queue. A download that fails its check is shown as failed, and turns back to success once repaired. The owner can overrule.
- **Rules out:** Writing History 'success' before the check.
- **Implemented in:** `download_queue/processing.rs` (History turned to failed when the item fails its check) and `download_queue/repair_app.rs::run_pending_repairs` (at start-up, every download still waiting for repair is turned to failed, so a quit between the success entry and the failure cannot leave it shown as a success); `history_service.rs`.
- **Issue:** #1583
- **Supersedes:** No decision record.
