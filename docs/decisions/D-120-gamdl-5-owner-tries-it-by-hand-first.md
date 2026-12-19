# D-120 — GAMDL 5: the owner tries it by hand first, then decides on building the sign-in

- **Date:** 2026-12-18
- **Question:** GAMDL 5.0 signs in to the person's own Apple Account (email, password, sometimes a code sent to their other Apple devices), acting like Apple's own app on a new device, and keeps that sign-in in a file on the computer. MeedyaDL still refuses it; the small safe updates are built either way. What should happen next?
- **Answer:** "You try it by hand first (Recommended)": the maintainer tries GAMDL 5 by hand, outside MeedyaDL, on their own account and sees what Apple shows. Then they decide whether to build the sign-in and offer 5.x.
- **Rules out:** Building the whole sign-in now and deciding afterwards; stopping all GAMDL 5 work. Nothing in Stage 2 (account file, sign-in box, wait lock, screens, help) is built until the maintainer has tried it and answered.
- **Implemented in:** Not built; the refresh in D-119 is the work done meanwhile. The trial itself is the maintainer's.
- **Issue:** #1580
- **Supersedes:** No decision record. It carries out the open question left by D-113.
