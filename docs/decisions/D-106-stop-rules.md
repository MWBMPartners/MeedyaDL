# D-106 — When work stops: what "clean" means, and no endless rounds

- **Date:** 2026-11-30
- **Question:** When do analysis, planning, building and review stop?
- **Answer:** Decide once and build. Analysis and planning get one pass, plus one check where the work is risky. A review "comes back clean" when no serious problem remains (data loss, security, broken or wrong behaviour a user would meet, a broken build). Those are fixed, then only the fixes are checked again. Smaller findings and unlikely edge cases become tracker issues and do not start another round. Work stops as soon as it is good enough to meet the request. If a third round still finds serious problems, say so, explain why it is not converging, and change the approach (smaller scope or simpler design).
- **The maintainer's words:** "we need to minimise this unneccessary 'never-ending' overthinking in future". In chat the same day: "also add it to our dev-team-plugin functions also....we need to minimise this unneccessary \"never-ending\" overthinking in future, it just ressults in endless loops, time wasting and never gets us anywhere".
- **Sources:** The machine-wide instructions (`~/.claude/CLAUDE.md`, outside this repository), which state the rule, its date and the first quotation. The chat quotation was passed on by the coordinating assistant session on 1 December 2026; nothing in this repository showed it before this record.
- **Rules out:** Starting another review round for smaller findings; repeating analysis or planning beyond one pass and one check of risky work; running further rounds past a third that still finds serious problems without saying so and changing approach.
- **Implemented in:** The machine-wide instructions. Adding it to the dev-team plugin was asked for; the plugin is outside this repository and this record does not say whether that is done.
- **Issue:** #1508
- **Supersedes:** nothing. Where this project's instructions say a review loop runs "until a round comes back clean", this says what clean means.
