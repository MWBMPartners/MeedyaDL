# D-143 — The tidying-up task is split in small moves, each proved unchanged

- **Date:** 2026-12-21
- **Question:** How is the ~2,850-line tidying-up ("enrichment") task in `download_queue/processing.rs` split without changing what it does (#1209)?
- **Answer:** Applied from the batch 10 plan and the standing rule that code moves are separate from logic changes, not asked again. (1) Before anything moved, a fixed file (`enrichment_golden/step_outline.txt`) recorded each step's heading and its switch, in order, plus an order test; every later move must leave it byte-identical. (2) The task moves into `download_queue/enrichment/` as one function with one bundle of inputs; steps move out one at a time as functions that return "stop" instead of ending the task. (3) The source-text tests read the old text put back together by one helper (`enrichment::processing_text`), so none is weakened or removed. (4) Each move is its own commit with no logic change. (5) What is done: the task itself and Steps 3 and 3b. What is left, because those parts share dozens of local values (album folder, file lists, tag results) that need a shared state type first: Steps 0 to 2g, the renames, Steps 4 to 6d, and the manifest write.
- **Rules out:** Changing a step's code, switch or order in the same commit as moving it; weakening a source-text test to make a move pass.
- **Implemented in:** `services/download_queue/enrichment/mod.rs`, `enrichment/media.rs`, `enrichment_golden/step_outline.txt`, tests `enrichment_steps_*` in `download_queue/tests.rs`.
- **Issue:** #1209
- **Supersedes:** None.
