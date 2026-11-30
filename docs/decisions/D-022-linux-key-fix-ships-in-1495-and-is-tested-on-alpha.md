# D-022 — Where the Linux saved-keys fix goes

- **Date:** 2026-11-30
- **Question:** A planning review judged the fix unsafe to ship before a hands-on test on a Linux desktop. Own pull request tested first, into #1495 and tested on `alpha`, or into #1495 held until tested?
- **Answer:** Into #1495, tested afterwards on `alpha`.
- **Rules out:** Holding #1495 for a Linux test, or a separate pull request for the fix.
- **Implemented in:** Commit `5927e4fa`.
- **Issue:** #1506
- **Supersedes:** nothing.
