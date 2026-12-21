# D-138 — The Arch Linux package is published with alpha (test) builds only until tested on a real Arch machine

- **Date:** 2026-12-21
- **Question:** When should the Arch Linux package and its in-app updating (#1504) reach beta, release-candidate and stable releases?
- **Answer:** Not yet. Applied from the principles (never publish what people cannot update; when unsure change nothing for existing installs), not a maintainer answer. Alpha builds only: the extra release steps run only on alpha tags, run after the .deb, .rpm and AppImage are uploaded and may fail without affecting them. Package name frozen as `meedyadl-bin`. The package is built in a container pinned by its digest, with no network and no secrets, checked byte for byte against the program it was made from, and uploaded only once signed. The Arch download row stays out of the download guides and the README until the real-machine checks pass (slice 2 in docs/plans/2026-12-09-b6d-arch-package-design.md). The next free decision number was D-138, so this is not the "D-137" the plan named.
- **Rules out:** Publishing the package on beta, release-candidate or stable before the real-machine checks; uploading an unsigned package; letting the Arch steps fail a release; a copy installed from the package updating by the AppImage route.
- **Implemented in:** `.github/workflows/release.yml` (steps "Build Arch kit" to "Sign and upload Arch package"), `scripts/release/updater-manifest.sh` (one row), `src-tauri/src/services/app_install_kind.rs`, `services/update_checker.rs`, `commands/updates.rs`, `src-tauri/tauri.conf.json` (`bundle.linux.pacman`).
- **Issue:** #1504
- **Supersedes:** Nothing.
