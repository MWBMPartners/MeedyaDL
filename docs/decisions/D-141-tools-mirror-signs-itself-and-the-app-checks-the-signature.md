# D-141 — Tools mirror: it signs itself on publish; the app checks the signature

- **Date:** 2026-12-21
- **Question:** Who allows each signature on the tools mirror (#1211)?
- **Answer:** The owner chose that the mirror signs automatically every time it publishes from its main branch, with its own signing key (minisign) and GitHub build records (attestations) as the fallback check (D-126). The app takes each file's fingerprint from the signed list, refuses a bad signature outright, and never accepts an unchecked mirror download. Applied from the standing principles, not put to the owner: a remote setting may only withdraw trust in a key, never add it; the app downloads only from the mirror's dated releases, never from `latest`. The design is docs/plans/2026-12-21-1211-mirror-signing-design.md.
- **Rules out:** A signature that needs a tap per publish (the recommended option, declined); signing on the owner's own computer; accepting an unsigned or unverified mirror download.
- **Weakness accepted:** anyone who can run the mirror's workflow on main gets a valid signature and attestation.
- **Implemented in:** Not built. Needs the owner to make and store the key and to merge a pull request in the mirror repository first; the app part stays on the working branch until the mirror signs.
- **Issue:** #1211 (and #1509 for the mirror rebuild)
- **Supersedes:** No decision record (carries out D-126).
