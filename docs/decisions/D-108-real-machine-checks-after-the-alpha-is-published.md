# D-108 — The real-machine checks run on the published alpha build

- **Date:** 2026-12-01
- **Question:** Do the real-machine checks happen before or after the first alpha is published, and may the alpha pull request be opened?
- **Answer:** After. The maintainer, in chat: "we'll run through the check list based on the updated alpha build, so that needs to be packaged/released first." The alpha pull request may be opened, on a condition. The maintainer, about opening it: "Yes, but only after 5 & 6 have been confirmed as done". Point 5 was secret scanning (now on for MeedyaDL and MeedyaSuite-core); point 6 was the standing-rules pointer for the maintainer's editor chat (now in place).
- **Sources:** The maintainer's words in chat on 1 December 2026, passed on by the coordinating assistant session, with what points 5 and 6 were and that both are done. Secret scanning was read as enabled on both repositories through the GitHub API on the same day; point 6 was not checked here.
- **Does not approve:** Merging the pull request (#1526). That still needs the maintainer's own say.
- **Rules out:** Holding the first alpha build back until the checks in #1522 have been run; treating this record as approval to merge.
- **Implemented in:** Pull request #1526 (`next-alpha` into `alpha`), opened and not merged. The text of #1522 has not been changed.
- **Issue:** #1508, #1522
- **Supersedes:** No decision record. None puts the real-machine checks before the first alpha: D-097 and D-103 make the first alpha wait for the tag changes, safe saving, warn-only checking and automatic repair, and both stand. It supersedes only the statements in #1522 (its opening line, and its "release blockers" where that means before the first alpha is published) that put those checks before the first alpha. The checks themselves, and what each says to report, are unchanged.
