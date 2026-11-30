# D-009 — How should outside pull request #1455 (removes two advisory ignores from `src-tauri/deny.toml`) be handled

- **Date:** 2026-11-24
- **Question:** How should outside pull request #1455 (removes two advisory ignores from `src-tauri/deny.toml`) be handled?
- **Answer:** Do our own fix instead of accepting it. The review found the change correct for `main` only and wrong for `alpha` (alpha's lock still holds a vulnerable `quick-xml` 0.36.2 via MeedyaSuite-core). Our own `main` tidy-up should also remove the ten withdrawn GTK advisory ignores. The contributor is to be thanked and told why.
- **Rules out:** Merging #1455 as it stands; applying it to `alpha` or `work-in-progress`.
- **Implemented in:** Not yet done. Follow-up work: main tidy-up, MeedyaSuite-core `quick-xml` bump (#1463).
- **Issue:** #1459 (decision list item (chosen at the #1459 question round))
- **Supersedes:** nothing.
