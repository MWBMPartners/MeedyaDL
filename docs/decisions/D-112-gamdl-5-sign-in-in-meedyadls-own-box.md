# D-112 — GAMDL 5 sign-in: MeedyaDL shows its own box and hands the answers to GAMDL

- **Date:** 2026-12-10
- **Question:** GAMDL 5 signs in with the person's own Apple Account (email, password and, when Apple asks, a verification code) and its own sign-in asks these in a terminal. How should MeedyaDL do the sign-in?
- **Answer:** MeedyaDL shows its own box for the email, password and verification code and hands the answers to GAMDL's own sign-in. The password is never stored or logged. No terminal window is opened. This is the maintainer's own choice. The other options considered were opening a terminal window for GAMDL to ask in, and asking the GAMDL project to provide another way.
- **Rules out:** Opening a terminal window for sign-in; storing or logging the password; waiting on a change from the GAMDL project before building the sign-in.
- **Implemented in:** Not yet built (plan `docs/plans/2026-12-10-gamdl5-preparation-plan.md`, step 2.3).
- **Issue:** #1580
- **Supersedes:** No decision record.
