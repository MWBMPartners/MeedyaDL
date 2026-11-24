# D-005 — For the Docker repo's Wrapper v2 1.0.0 line, may built images be published, given they contain Apple's files

- **Date:** 2026-11-24
- **Question:** For the Docker repo's Wrapper v2 1.0.0 line, may built images be published, given they contain Apple's files?
- **Answer:** The public gets a build kit only (scripts people run themselves to build locally); no built image is published for the public. The repository owner's own built image is used internally for testing only.
- **Rules out:** Publishing built images that contain Apple's libraries.
- **Implemented in:** Proposal patches for https://github.com/MeedyaSuite/dockerWrapperForMeedyaDL (not yet applied there). Internal test image: not yet built, needs the Apple app file and a trusted build machine.
- **Issue:** #1459 (decision list item D4)
- **Supersedes:** nothing.
