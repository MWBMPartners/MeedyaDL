# D-031 — The offline installer

- **Date:** 2026-11-30
- **Question:** Should the offline installer be made to work, or removed?
- **Answer:** Removed. The reasons are recorded on #1503: it never put anything into an installer, gathered no Python runtime, could overwrite the normal release files, and several parts cannot legally be redistributed by the project (this is not legal advice).
- **Rules out:** Building a full offline installer now. A later "install from a folder you filled yourself" feature was not chosen.
- **Implemented in:** `.github/workflows/release.yml` (input and steps removed), `THIRD_PARTY_NOTICES.md` (the source offer covers the mirror copies), `DEV_NOTES.md` "CI Packaging". On a work branch, not merged. Mirror licence duties: #1509.
- **Issue:** #1503
- **Supersedes:** nothing.
