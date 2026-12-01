# D-041 — The step that applies branch protection rules never deletes one

- **Date:** 2026-11-30
- **Question:** May the workflow that applies the branch protection rules delete a rule on GitHub that no file in the repository names?
- **Answer:** No. It never deletes a rule it has no file for. This holds for `main`, and `alpha` must get the same change before it is promoted to `main`.
- **Rules out:** Any automatic deletion of rules by that workflow.
- **Implemented in:** `.github/workflows/apply-branch-rulesets.yml`: on `fix/main-safety-checks` (commit `08c041f9`) and, for `alpha`, on the `next-alpha` work branch. Neither is merged.
- **Issue:** #1241, #1510
- **Supersedes:** nothing recorded as a decision. It replaces the clean-up behaviour added under #1219.
