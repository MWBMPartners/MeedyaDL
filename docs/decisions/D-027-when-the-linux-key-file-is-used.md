# D-027 — When MeedyaDL starts using the Linux key file

- **Date:** 2026-11-30
- **Question:** When should MeedyaDL start using the key file?
- **Answer:** Ask once, when saving a key first finds no keyring, and remember the answer. A locked keyring never leads to the file.
- **Rules out:** Using the file without asking, asking every time, and falling back to the file when the keyring is only locked.
- **Implemented in:** Not yet built.
- **Issue:** #1506
- **Supersedes:** nothing.
