# #1211 / D-126 — signing the tools mirror (design)

Planner: Opus, High. 21 Dec 2026. Read-only; nothing in the repo was changed.

## Facts checked (not assumed)
- The mirror is `MeedyaSuite/MeedyaSuite-tools`. `MeedyaSuite/MeedyaDL-Tools` is an old name that GitHub now redirects to it. The app reads `[mirror] github_repo` in `src-tauri/tool-versions.toml`, set to `"MeedyaSuite/MeedyaSuite-tools"`, `release_tag = "latest"`.
- The mirror's `populate.yml` builds every day at 06:00 UTC and on each push to main. It makes a release with a date name (`2026-12-20`, or `.2` if there is a second build that day), then deletes and remakes `latest` with the same files. A build that only rebuilt some tools copies the other files from the old `latest`. It writes `SHA256SUMS`. There is no signature and no attestation (GitHub's attestation list for the current `SHA256SUMS` answers 404). The whole workflow has `contents: write` permission, including the runs started by pull requests. Its actions are pinned by version tag, not by commit ID.
- How the app trusts a file today: `get_mirror_download_url` (`services/dependency_manager.rs`) takes GitHub's `digest` for the file, plus an optional pin in `[mirror.asset_hashes]` (`combine_fingerprints`; if both are there they must agree). If GitHub refuses because of its rate limit, the app reads `SHA256SUMS` with a plain download instead (`asset_from_checksum_file`, which reads the list strictly). `archive::download_and_extract_verified` then refuses any file whose fingerprint does not match. Every one of these fingerprints comes from the same place as the files, which is the gap #1211 describes.
- `minisign-verify` 0.3.0 (MIT, no dependencies, written by the author of minisign) is already in `Cargo.lock`, through Tauri's updater. Its "trusted comment" is covered by the signature. It refuses a signature made with a different key (`UnexpectedKeyId`).
- Sigstore checking is offered by `sigstore-verify` 0.18 (Apache-2.0, from the `sigstore/sigstore-rust` repository, which is maintained; there are separate crates for bundles and the trusted root). The older `sigstore` 0.16 crate uses OpenSSL by default. Not yet proved: that `sigstore-verify` checks GitHub's attestation format (a DSSE envelope holding an in-toto statement). Step B1 below is the test of that.

## What is signed, and by whom
1. **Signature (first check).** Each dated release gets `SHA256SUMS.minisig`, a minisign signature over that release's `SHA256SUMS`. Its trusted comment reads `meedya-mirror v1 repo_id=<the repository's number> tag=<date tag> made=<UTC time>`. Only the mirror's own `upload-release` job signs, and only for runs on main. That job runs in a GitHub "environment" (a set of protected secrets) called `mirror-signing`, which only main can use. The private key is a secret in that environment and in no other place.
2. **Attestation (fallback).** The same job runs `actions/attest-build-provenance` (pinned by commit ID) once, naming every file it publishes, `SHA256SUMS` included, so all of them are covered. GitHub signs it through Sigstore, and it is recorded in Sigstore's public log. It proves "made by `populate.yml` on main of repository number N".
3. **Carried-forward files.** Before the job copies a file from the old `latest`, it checks the old release's signature and the file's entry in its list. If either check fails, it builds everything again from scratch. The new signature and attestation cover the carried files only because the job has checked them in this way.

## Where the public key lives in the app
In the build, as a setting in `tool-versions.toml`; it is not a secret. `[mirror.signing] trusted_keys = ["RW…"]` holds one or two public keys (two only while a key is being replaced). `revoked_key_ids = []`. `attestation_repo_id`, `attestation_owner_id`, `attestation_workflow = ".github/workflows/populate.yml"` and `attestation_ref = "refs/heads/main"`. The app matches the repository by its number, which does not change when a repository is renamed (this one has been renamed once).

## How the app checks a mirror download (order)
1. Download `SHA256SUMS` and `SHA256SUMS.minisig` with a plain download from `latest`. This is not the GitHub API, so the rate limit does not apply.
2. **Signature.** Try each trusted key that has not been withdrawn.
   - **Valid:** the trusted comment must name the right repository number and a date tag of the right form. That tag decides which release the files come from: `releases/download/<tag>/<file>`, never `latest`, so the files cannot be swapped halfway through. The file's fingerprint comes from the signed list.
   - **Signed with a trusted key but not valid**, or a valid signature whose trusted comment does not match: **refuse**, with no fallback. Treat it as tampering.
   - **No signature file, a key the app does not know, or a withdrawn key:** go to step 3.
3. **Attestation.** `GET /repos/<repo>/attestations/sha256:<file digest>`. Check the bundle against Sigstore's trusted root, which is built into the app (refreshed by a CI job, never fetched while the app runs). Then check that the issuer is `token.actions.githubusercontent.com`, the repository number and owner number are right, the workflow path and branch are right, the run was not started by a pull request, and the attestation names this file's fingerprint. If all of that passes, use that fingerprint. Write one line in the activity log: "checked by build record; signature not available".
4. **Neither check passes** (no signature, and no attestation, or GitHub's rate limit, or no internet): **refuse to use the mirror** for this file. Plain message: "MeedyaDL could not confirm this download came from its own tools mirror, so it did not use it. Try again later." Any copy already on disk is kept. The other sources (system copy, the tool's own site) still run as they do now. The app never falls back to "unchecked".
5. **Then, as today:** GitHub's `digest` and any pin in `[mirror.asset_hashes]` must AGREE with the confirmed fingerprint (a disagreement refuses the file). `download_and_extract_verified` checks the bytes. The new step is a requirement added in front of today's checks, and nothing is removed, so today's protection can only get stronger. `ToolDownload` gets a `trust: MirrorTrust::{Signed, Attested}` field, which only `verify_mirror_entry` can create. A mirror download without one does not compile.

## Key custody, replacement and withdrawal (owner actions only; Claude never makes or handles a key)
- **Making the key:** the owner runs `minisign -G` on their own machine. The private key goes into the `mirror-signing` environment secret. A copy protected by a password goes into the owner's password manager, the only backup. The public key is published in three places: the mirror README, `tool-versions.toml`, and this decision.
- **Planned replacement (about every two years):** make key 2 → ship an app build that trusts keys 1 and 2 → switch the mirror to sign with key 2 → once most people have that build (or after 90 days), remove key 1 in the next build. Old builds that only know key 1 move to the attestation check, so they keep working.
- **Key stolen:** the owner deletes the secret, adds key 1's number to `revoked_key_ids`, and ships a build. Builds that have this go to the attestation check. Recommended extra: a remote feature setting `mirror-key-<id>` that can only ever *withdraw* trust, so older builds stop trusting the stolen key straight away. An attacker who switched it off could only force the attestation check, so it is safe. Old builds without either change stay exposed until they update. This is a known limit of every signing method.
- **Key lost (not stolen):** do the planned replacement. Meanwhile the attestation check keeps downloads working. This is the main reason to have the fallback.

## Rust crates
- Signature: `minisign-verify` (already present; set it as a direct dependency at `0.3`, MIT). Do not call an outside program: users do not have `minisign`, `gh` or `cosign`.
- Attestation: `sigstore-verify` with its default features off. Use the built-in trusted root (`trusted_root.json`), not the feature that fetches it over the network. Use rustls, never OpenSSL. `cargo deny check licenses` must pass. If the app grows by more than about 3 MB, stop and report.
- Tests only: `minisign` 0.11 (MIT) as a dev-dependency, which makes a throwaway key while the test runs, so no private key is ever committed and gitleaks has nothing to find.

## Steps for a Sonnet builder (Medium effort)
- **A — mirror repository (a separate PR in MeedyaSuite-tools, which the owner merges):**
  - A1. Pin every action by commit ID. Give each job only the permissions it needs. PR runs get `contents: read` and never reach the signing job.
  - A2. `upload-release`: `environment: mirror-signing`, plus `id-token: write` and `attestations: write`. Steps in this order: check the carried-forward files (above) → write `SHA256SUMS` → sign it (minisign installed at a pinned version and fingerprint, key read from the secret and passed in through a file, never put on the command line) → attest all files → create the dated release → `latest`.
  - A3. Publish the public key and a "how to check" section in the README. Leave a stated gap for the source-code files of #1509, so they are signed and attested the same way.
- **B — MeedyaDL (work branch):**
  - B1. **Test first (stop if it fails):** an ignored test that checks a real public GitHub attestation bundle (fixture: an attested `cli/cli` release file) with `sigstore-verify`. If it cannot check that DSSE format, stop and report.
  - B2. New `src-tauri/src/services/mirror_trust.rs`:
    - Pure `parse_signing_config`.
    - `check_signature(sums, sig, keys, revoked) -> SigOutcome::{Valid{tag}, Tampered, Unavailable}`.
    - `parse_trusted_comment`.
    - `check_attestation(bundle_json, digest, identity, root) -> AttOutcome`.
    - async `verify_mirror_entry(asset_prefix) -> MirrorTrust`.
  - B3. `dependency_manager.rs`: `get_mirror_download_url` calls B2 first and builds the file address from the signed tag. Add `trust` to `ToolDownload`. Keep `combine_fingerprints` as the agreement check. The rate-limit path through `asset_from_checksum_file` now also needs the signature. `tool-versions.toml`: add the `[mirror.signing]` section and fix the comment there that says tampering by the publisher's own account is not covered.
  - B4. `src-tauri/sigstore/trusted_root.json`, read with `include_str!`. A workflow `refresh-sigstore-root.yml` opens a PR when Sigstore's root changes.
  - B5. Audit check `tools/audit-checks/check_mirror_trust.py`: at least one key, keys well formed, all identity fields set, and a source check that `mirror_trust.rs` never makes `MirrorTrust` outside its one function. Prove it fails on a deliberately broken tree.
  - B6. Plain-English messages. Update `help/tools.md` (by effect only: "MeedyaDL checks that tools from its mirror are genuine"), `THIRD_PARTY_NOTICES.md` (the mirror section), `DEV_NOTES.md`, `.claude/CLAUDE.md` (the SHA-256 point), and the handoff. CHANGELOG is left to git-cliff.

## Test plan (only the throwaway test key)
- Signature: valid; one byte of `SHA256SUMS` changed (Tampered); trusted comment changed (Tampered); wrong repository number in the comment (Tampered); unknown key (Unavailable, then the attestation check); withdrawn key (Unavailable); signature file missing (Unavailable); legacy-mode signature refused; two trusted keys, signed with the second (Valid).
- Order: signature Tampered never calls the attestation check (a fake attestation that would pass is passed in, and the test checks it was not used). Both unavailable leads to refusal and no download is started. A signed fingerprint that disagrees with GitHub's `digest` or the pin is refused.
- Attestation: the saved real bundle with the right identity for its source passes the cryptographic check; wrong workflow, wrong repository number, `pull_request` event, a fingerprint not named in it, and an edited bundle are each refused; the rate-limit answer leads to Unavailable.
- Wiring: a source test that every mirror call goes through `verify_mirror_entry`, and that `latest` never appears in a file download address. These run in CI (`cargo test`).
- Live check (NOT RUN until the mirror signs): a scheduled job in this repository checks the current mirror release with the app's own code.

## Order of release (so nothing breaks)
The mirror must sign and attest (A) **before** any app build that requires it (B) is released. Until A is live, B stays on the work branch. The live check must pass before B is merged.

## Needs the owner, or a real machine
- Making the key, storing the secret, creating the `mirror-signing` environment, and merging A in the mirror repository.
- Optional: turning on GitHub's "immutable releases" setting for the mirror's dated releases (a repository setting).
- A real install from the signed mirror on macOS, Windows and Linux. An install while rate-limited, to see the fallback and the refusal message.

## Risks
- `sigstore-verify` may not check GitHub's format (step B1 finds out early).
- The app gets bigger.
- A stale built-in Sigstore root can only make the fallback *fail* (refuse); it can never make a bad file pass.
- Anyone who can run the mirror workflow on main gets both a signature and an attestation, unless Q1 is (b).
- Rolling back to an older signed release: an attacker could serve an old, validly signed list with older tool versions. Follow-up issue: remember the newest signed date seen, and warn below it.
- `versions.json` (used for update checks) is still not signed. Follow-up issue: publish it as a release file covered by `SHA256SUMS`.
- Old app builds keep trusting a withdrawn key (see the remote setting above).

## Questions for the owner (each stands alone)
**Q1. Who allows each signature?**
Background: the mirror rebuilds itself whenever a tool upstream changes (often several times a week). The signing key will be kept as a protected secret on GitHub. A GitHub "environment" can also require a named person to click Approve before a job that uses the secret runs.
- **(a) Signed automatically on main.** Nothing to do. But anyone who manages to run the mirror's workflow could also sign, so the signature proves about the same as the attestation.
- **(b) The owner clicks Approve before each publish** (one tap in GitHub's app). A release then waits, unsigned and unpublished, until it is approved. The signature then proves "the owner allowed this", which the attestation cannot.
- **(c) The owner signs on their own computer.** Strongest, but every mirror update waits for the owner at their desk.
- **Recommended: (b).** It is what makes the two methods do different jobs, which is the point of D-126, and the cost is one tap per mirror update.

**Q2. May a remote feature setting withdraw trust in a signing key?**
Background: an app on someone's computer only learns that a key was stolen when it updates.
- **(a) Yes.** MeedyaDL's existing remote feature settings could switch off a key straight away. The setting can only remove trust, never add it, so misuse can only force the slower fallback check.
- **(b) No.** Only new app builds withdraw a key.
- **Recommended: (a).**

**Q3. Should the app take files only from the dated releases, never from `latest`?**
Background: today `latest` is deleted and remade at each build, so a download that crosses a rebuild can mix files from two builds. The signed list names its dated release.
- **(a) Yes.** Use `latest` only to find the newest signed list, then download from the dated release it names.
- **(b) No.** Keep downloading from `latest`.
- **Recommended: (a).** This also helps #1509's fixed-version source duties.

---

## Owner's answers (21 December 2026, recorded as D-141)

- **Q1 (who allows each signature):** the owner chose (a), the mirror signs by itself every time it publishes from its main branch. (The recommendation was (b), a tap to approve. The trade-off was explained: with (a), anyone who can run the mirror's workflow on main gets a valid signature, so the signature protects against tampering with files after publishing and against a stolen download account, but not against a changed workflow.)
- **Q2 (a remote setting may withdraw trust in a key, never add it) and Q3 (download only from the dated releases, never from `latest`):** not put to the owner; settled from the standing principles (safe default, never lose the only good copy) and listed in D-141 as applied from the principles.
- Nothing is built. Part A needs the owner to make the key and merge a pull request in the mirror repository.
