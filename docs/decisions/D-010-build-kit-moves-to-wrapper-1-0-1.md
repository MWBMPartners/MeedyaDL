# D-010 — Should our Docker build kit move from Wrapper v2 1.0.0 to 1.0.1

- **Date:** 2026-11-26
- **Question:** Should our Docker build kit move from Wrapper v2 1.0.0 to 1.0.1?
- **Answer:** Move to 1.0.1. People get the first-time sign-in fix and the ARM start-up fix, and need GAMDL 4.1.2 or newer.
- **Rules out:** Keeping the kit's 1.0 line on 1.0.0, or offering both 1.0.0 and 1.0.1.
- **Implemented in:** Not yet carried out. Target: `MeedyaSuite/dockerWrapperForMeedyaDL`, the 1.0 line.
- **Issue:** #1483
- **Supersedes:** nothing. D-006 (lines separate, `latest` stays 0.0.2) still applies.
