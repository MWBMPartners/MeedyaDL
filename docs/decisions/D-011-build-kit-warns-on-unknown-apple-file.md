# D-011 — When the Apple app file given to the kit's build has a different whole-file fingerprint from the known one, what should happen

- **Date:** 2026-11-26
- **Question:** When the Apple app file given to the kit's build has a different whole-file fingerprint from the known one, what should happen?
- **Answer:** Warn and carry on. The wrapper's own build still refuses a file whose parts are wrong.
- **Rules out:** Refusing on the whole-file fingerprint alone, or dropping the warning.
- **Implemented in:** Not yet carried out. Target: `scripts/build-line-1.0.sh` in `MeedyaSuite/dockerWrapperForMeedyaDL`.
- **Issue:** #1483
- **Supersedes:** nothing (the refusal was a build choice with no record).
