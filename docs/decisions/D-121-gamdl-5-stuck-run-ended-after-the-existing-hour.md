# D-121 — On GAMDL 5 only, a stuck run is ended after the existing one-hour limit

- **Date:** 2026-12-18
- **Question:** Rule D-109 point 11 leaves a stuck download running and starts the next one, in case the stuck one finishes late. GAMDL 5 allows one run per Apple Account sign-in and refuses a second at once, so on GAMDL 5 that rule cannot work as written. What should happen to a stuck GAMDL 5 download?
- **Answer:** "Wait one hour, then end it (Recommended)": on GAMDL 5 only, wait up to the one hour the rule already uses, then end the stuck run so the queue moves on.
- **Rules out:** Ending it the moment it is marked stuck; never ending it (the queue could wait for ever behind it). GAMDL 3 and 4 are unchanged: their rule in D-109 point 11 stands.
- **Implemented in:** Not built. It only matters if GAMDL 5 is ever offered, and belongs to Stage 2's wait lock (work package B4 of the 18 December plan).
- **Issue:** #1580
- **Supersedes:** No decision record. It sets the GAMDL 5 case of D-109 point 11.
