# D-046 — Usage statistics: where they go, the ID, and asking first

- **Date:** 2026-11-30
- **Question:** Which service receives the statistics, what identifies a report, and is the person asked before anything is sent?
- **Answer:** MeedyaSuite's own API (MWBM-intAppsAPI). Reports carry a random ID made by MeedyaDL, shown in About (or similar) so it can be quoted to support. The person is asked once to switch sending on; nothing is sent unless they do.
- **Rules out:** A third-party statistics service; sending by default; asking repeatedly.
- **Implemented in:** Not yet carried out. The other design questions on #1295 still have to be settled (D-032).
- **Issue:** #1295
- **Supersedes:** nothing. It settles some of the design questions under D-032.
