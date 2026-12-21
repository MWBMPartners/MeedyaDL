# D-132 — Keep the seven unused backend commands; mark them reserved for future use

- **Date:** 2026-12-21
- **Question:** What should happen to the seven backend commands nothing calls (#1160)?
- **Answer:** Keep them: they were created for a reason and may be used later. Mark each as reserved with a short comment saying why it is unused. The tempo (BPM) feature is kept until its accuracy has been measured, before it is connected.
- **Rules out:** Deleting the commands.
- **Implemented in:** Built in the enhancement pull request to alpha (branch `work/enhancements`).
- **Issue:** #1160
- **Supersedes:** No decision record.
