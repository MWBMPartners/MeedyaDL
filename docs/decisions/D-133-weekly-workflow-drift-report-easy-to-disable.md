# D-133 — A weekly report of workflow-file differences between branches, easy to switch off

- **Date:** 2026-12-21
- **Question:** How should differences between workflow files on the four channel branches be shown (#1137 part B)?
- **Answer:** A weekly report against a list of files that must be identical, updating one tracking issue and quiet when all match, with an easy way to disable it entirely later (for example a single repository variable).
- **Rules out:** Automatic copying between branches; reporting on every push.
- **Implemented in:** Built in the enhancement PR: `.github/workflows/branch-drift-report.yml` (script and file list in `.github/scripts/`; `DRIFT_REPORT_ENABLED=false` switches it off).
- **Issue:** #1137
- **Supersedes:** No decision record.
