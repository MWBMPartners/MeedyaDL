# D-126 — The tools mirror is signed with our own key, with GitHub attestations as a fallback

- **Date:** 2026-12-21
- **Question:** How should the tools mirror (#1211) sign its file lists?
- **Answer:** A combination of both: our own signing key (minisign) and GitHub build attestations as a fallback. A design is needed for how the two fit together.
- **Rules out:** Choosing only one method; leaving the mirror unsigned.
- **Implemented in:** Not built; design first, done with the #1509 mirror rebuild.
- **Issue:** #1211
- **Supersedes:** No decision record.
