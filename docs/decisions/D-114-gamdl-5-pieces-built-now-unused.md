# D-114 — Build the GAMDL 5 command and error pieces now, unused while GAMDL 5 is refused

- **Date:** 2026-12-10
- **Question:** Should steps 1.4 and 1.5 of the GAMDL 5 preparation plan (the 5.x error messages and the 5.x command) be built before 5.0 is released?
- **Answer:** Yes. Build them now, thin and unused while GAMDL 5 is refused, even though the branch they were read from may still change.
- **Rules out:** Waiting for a 5.0 release before building them; letting anything in them be reached while 5.x is refused; changing GAMDL 3.x or 4.x behaviour for them.
- **Implemented in:** Plan steps 1.4 and 1.5, on branch `work/gamdl5-prep`.
- **Issue:** #1580
- **Supersedes:** No decision record.
