# D-026 — How the Linux key file is protected

- **Date:** 2026-11-30
- **Question:** Where a Linux computer has no keyring and MeedyaDL keeps saved keys in a file, how should that file be protected?
- **Answer:** Readable only by the user's account, and not encrypted.
- **Rules out:** Scrambling the file with the computer's ID, and asking for a typed password.
- **Implemented in:** Not yet built.
- **Issue:** #1506
- **Supersedes:** nothing.
