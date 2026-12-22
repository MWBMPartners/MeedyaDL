# D-123 — History shows a download that fails its file check as failed

- **Date:** 2026-12-21
- **Question:** Should a download that fails its file check be written to History as a success (as today) or as failed?
- **Answer:** Settled by the assistant from the owner's principles (not asked): History mirrors the queue, as D-115 already does for the queue. A download that fails its check is shown as failed, and turns back to success once repaired. The owner can overrule.
- **Rules out:** Writing History 'success' before the check.
- **Implemented in:** `download_queue/processing.rs` (History turned to failed when the item fails its check) and `history_service.rs`. Known limit: if MeedyaDL quits between the success entry and the failure being recorded, History keeps showing success; marking by link at start-up was rejected because it could turn a later good download of the same link to failed for ever.
- **Issue:** #1583
- **Supersedes:** No decision record.
