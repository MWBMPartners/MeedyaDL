# D-137 — Usage statistics: the event list and how long reports are kept

- **Date:** 2026-12-21
- **Question:** Which events may MeedyaDL send as usage statistics once a person says yes (#1295), and how long does the server keep each install's reports?
- **Answer:** Event list: the recommended one (random install ID shown in About with a Reset button, app version, platform, the date, and per-service counts of downloads started, finished and failed) plus the extras processor type and update channel, but no reports on idle days (a report is sent only on days with downloads). Retention: per-install reports deleted after 13 months; whole-app totals with no install ID kept for ever. The design document is docs/plans/2026-12-21-1295-usage-statistics-design.md. The switch is worded 'usage statistics', not 'anonymous' (the install ID makes the reports pseudonymous). The statistics address must be left out of the server's general request log so 'IP not stored' is true.
- **Rules out:** Reports on idle days; keeping per-install reports for ever; calling the switch 'anonymous'.
- **Implemented in:** Not built. Waits for the statistics address on the server side (outside this repository); the switch stays disabled meanwhile.
- **Issue:** #1295
- **Supersedes:** No decision record (settles the open points of D-032 and D-046, as D-131 set out).
