# D-058 — The tag work joins the same `alpha` merge, which waits for the library change

- **Date:** 2026-11-30
- **Question:** Does the next pull request into `alpha` wait for the shared library's tag change, and do the tags get their own release?
- **Answer:** The `alpha` pull request waits for the library change to be merged. The tags are done as separate work but go into the same upcoming `alpha` merge, giving one `alpha` release.
- **Rules out:** Opening the pull request into `alpha` ahead of the library change; a separate release for the tag work.
- **Implemented in:** Not yet carried out.
- **Issue:** #1444, #1508
- **Supersedes:** nothing.
- **Superseded in part by:** D-067 (the single `alpha` release only: there are now two. The tag work is in the first, and the wait for the library change was not withdrawn)
