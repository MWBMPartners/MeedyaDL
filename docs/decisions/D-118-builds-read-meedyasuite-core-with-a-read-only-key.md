# D-118 — Builds read the private MeedyaSuite-core library with a read-only key

- **Date:** 2026-12-18
- **Question:** MeedyaSuite-core (MWBM's shared code library) became private on 14 December 2026. MeedyaDL's build downloads it, so every build, test and release job failed. Was making it private deliberate, and how should the builds get at it?
- **Answer:** Keep it private; give the builds a read-only key. (The maintainer's answer, 18 December 2026: "Keep it private; give the builds a read-only key".) The key is a fine-grained GitHub access token with *Contents: read-only* on MeedyaSuite-core and nothing else, owned by MWBMPartners, stored as the secret `MEEDYASUITE_CORE_READ_TOKEN` under both Actions and Dependabot. The maintainer creates it; nothing here creates, reads or prints it.
- **Applied from the maintainer's principles (not new answers; each can be overruled):**
  - A missing or rejected key makes the job fail with one plain message. It never skips, forks included, because a skipped check shows a green tick for code nobody built.
  - The key reaches the core repository only (a git `insteadOf` rule for that one address, in the runner's own git settings), never a file in the repository, `Cargo.lock` or a cache. A last step in the CI backend job fails if it ever lands in the cargo folder or the checkout.
  - The step refuses to run on a self-hosted machine.
  - cargo-deny 0.19.0 runs as a pinned, checksum-checked program on the runner (the Docker container action could not see the git setting), with the same arguments the container used.
  - The language-policy check (a copy of core's master script, never edited here) runs through `scripts/media-lang/run_check_copies_with_key.py`, which adds the key to its downloads. The master script should learn to do this itself, after which the wrapper is retired.
  - Builds warn 30 days before the key expires. A fine-grained key was chosen because a deploy key cannot be used by Dependabot or read files through GitHub's web interface, and a GitHub App needs two secrets and short-lived keys Dependabot cannot use. Limit: the key belongs to the maintainer's own GitHub account.
  - The update checker asks the current home `MWBMPartners/MeedyaDL` first and the planned `MeedyaSuite/MeedyaDL` second (the planned address does not exist yet, so asking it first only added failed requests), and the tools mirror is spelled exactly `MeedyaSuite-tools`.
- **Rules out:** Making core public again; copying core into this repository; a key that can read more than core; skipping Rust checks when the key is missing; putting the key in `Cargo.toml`, `Cargo.lock`, the repository or the cache.
- **Implemented in:** `.github/actions/core-access/action.yml`, `.github/scripts/core_access.sh`, `.github/actions/install-cargo-deny/action.yml`, `.cargo/config.toml`, the workflows listed in DEV_NOTES.md ("Building with the private core library"), `scripts/media-lang/run_check_copies_with_key.py`, `.github/dependabot.yml`, `src-tauri/src/services/update_checker.rs`.
- **Issue:** to be opened (the coordinator links it to pull requests #1594, #1595, #1596 and #1597).
- **Supersedes:** None. It changes the practice recorded in the standing rule "MeedyaSuite-core is read from GitHub, never the local checkout" only in that reading it now needs the key.
