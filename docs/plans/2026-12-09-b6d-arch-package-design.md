_Plan note, 9 Dec 2026. Terminal line: still to be built; see .github/HANDOFF.md (LATEST). If shipped, replace this line with the commit that shipped it._

# B6d design: the Arch Linux package with in-app updating (#1504, D-020)

Design only. Read from `origin/alpha` and the work branch on 9 Dec 2026. Tauri versions in use: cli 2.13.0 (bundler 2.11.0), tauri 2.13.0, tauri-utils 2.11.0, tauri-plugin-updater 2.14.1 (newest 2.x on crates.io).

## What the sources say (checked, not assumed)
1. **The "pacman" target is not an installable package.** Bundler 2.11 (`crates/tauri-bundler/src/bundle/linux/pacman.rs`) makes `bundle/pacman/MeedyaDL_<ver>_x86_64.tar.gz` (the app's file tree), a `PKGBUILD` and a `.SRCINFO`: a kit for the AUR (the Arch user-run package collection). Someone must still run `makepkg` on it to get a real `.pkg.tar.zst` that `pacman -U` installs. The release notes confirm "pacman" is now part of `"all"`; with `targets: "all"` and `args: ''`, the Linux x64 job DOES now build the kit (pacman-only code is compiled for Linux, so macOS/Windows/ARM jobs are unaffected).
2. **Nothing uploads it today.** The pinned tauri-action (`73fb8653`) only knows `.deb`, `.rpm`, `.AppImage` file names, so the kit is built and thrown away. Nobody can have installed it: there is no installed base to protect yet.
3. **Nothing signs it.** `sign_updaters()` in tauri-cli 2.13 `bundle.rs` signs only Updater/NSIS/MSI/AppImage/Deb/Rpm. No `.sig` for pacman.
4. **The updater add-on cannot install it, and would do harm if pointed at it.** The bundler marks the program as "pacman" (`__TAURI_BUNDLE_TYPE_VAR_PAC`, so `tauri::utils::platform::bundle_type()` returns `Some(Pacman)`), but `installer_for_bundle_type()` in the add-on maps Pacman to nothing. It then asks the manifest only for `linux-x86_64` (the AppImage) and `install_inner()` falls through to `install_appimage()`, which tries to move `/usr/bin/meedyadl` aside and drop an AppImage in its place. As an ordinary user that fails with a permission error; it can never be right. The add-on does run `pkexec dpkg -i` / `pkexec rpm -U` for .deb/.rpm (then zenity/kdialog sudo, then terminal sudo), but has no pacman route. No upstream issue or code adds one.
5. **What the add-on does offer that we can use:** `updater_builder().target("linux-x86_64-pacman")` makes it look up exactly that manifest key; `Update::download()` returns the bytes only after checking the signature against our public key. So MeedyaDL can download through the add-on and do the install step itself.
6. Version text: bundler turns `1.13.0-alpha.74` into pacman version `1.13.0_alpha.74`. Package name defaults to `<name>-bin` and gets `provides`/`conflicts` for the plain name.

## The design
**Route:** CI turns the kit into a real `.pkg.tar.zst` with `makepkg`, signs it with the Tauri signer, uploads both, and the manifest gets key `linux-x86_64-pacman`. The app, when it knows it was installed from that package, downloads through the add-on (signature checked) and installs with `pkexec /usr/bin/pacman -U --noconfirm <file>`. The key name matches Tauri's own short name for the bundle type, so if the add-on ever gains a pacman installer it will most likely ask for this same key.

### Slice 0 - now, on the work branch (keeps output exactly as before)
- `release.yml`, Linux x64 matrix entry: `args: '--bundles deb rpm appimage'` (same pattern the ARM entries already use). Do NOT change `bundle.targets` in `tauri.conf.json`: that also drives the macOS build and its updater archive, a bigger change than needed. Principle: when unsure change nothing; this removes a new failure point that publishes nothing.

### Slice 1 - the whole route, published on alpha tags only
CI (`.github/workflows/release.yml`):
- Linux x64 entry: `--bundles deb rpm appimage pacman`; one extra step uploads `bundle/pacman/{*.tar.gz,PKGBUILD}` as a workflow artifact (`actions/upload-artifact`, SHA-pinned).
- New job `arch-package` (`needs: publish`, `continue-on-error: true` like the ARM builds, NO secrets): runs in `archlinux:base-devel@sha256:<digest>` (pinned by digest, so Docker checks what it downloads; keep the digest in `scripts/release/arch/Dockerfile` so Dependabot's docker watcher can raise it). As an unprivileged user: `makepkg -f --nodeps` (makepkg checks the kit's sha512 itself). Rename to `MeedyaDL_${v}_x86_64.pkg.tar.zst`; upload as artifact.
- New job `arch-sign-upload` (ubuntu-24.04, `needs: arch-package`, `continue-on-error: true`): (a) integrity check: `usr/bin/meedyadl` inside the package must be byte-identical to the one in the kit (so the container could not swap the program); (b) sign: `npm ci --ignore-scripts`, then `npx tauri signer sign <file>` with the key and password only in that step's `env` (the signer reads them from the environment; never on the command line, no `set -x`); (c) only if both exist, `gh release upload --clobber` the package AND its `.sig` together, and only when the tag contains `-alpha.` (one `if:` line). Package without signature is never uploaded.
- `finalize-release`: `needs: [publish, arch-sign-upload]`, keep `if: always() && needs.publish.result != 'cancelled'`.
- `tauri.conf.json` `bundle.linux.pacman`: freeze `pkgname: "meedyadl-bin"` (a later rename would make pacman install a second copy beside the first), `depends: ["webkit2gtk-4.1", "gtk3"]`, `optdepends: ["libayatana-appindicator: tray icon"]`, `desktopTemplate` and `files` (the mime xml) the same as deb/rpm. Set `release: "1"`.

Manifest (`scripts/release/updater-manifest.sh`): one row in `manifest_rows()`:
`MeedyaDL_${v}_x86_64.pkg.tar.zst.sig|MeedyaDL_${v}_x86_64.pkg.tar.zst|linux-x86_64-pacman`
No other edit: the rebuild seeds from the published manifest and only adds; the build guard warns if a package is published unsigned; the verify expects `linux-x86_64-pacman` only when its `.sig` is on the release, so beta/rc/stable (no package) expect nothing new.

App (`src-tauri/src/commands/updates.rs`, `services/update_checker.rs`, new small `services/app_install_kind.rs`):
- `install_kind()` = `tauri::utils::platform::bundle_type()`; pure `updater_key(os, arch, kind)` -> `linux-x86_64-pacman` for Pacman, `{os}-{arch}-deb/-rpm/-nsis` etc. otherwise. `verify_manifest_has_platform()` and `get_platform_asset_patterns()` (add `_x86_64.pkg.tar.zst`) use it for Pacman, so the banner is shown only when the release really has the package.
- `download_and_install_app_update`: for Pacman, build with `.target("linux-x86_64-pacman")`, call `update.download(...)` (signature checked), NEVER `install()`/`download_and_install()`. Check zstd magic bytes (`28 B5 2F FD`). Write to a new 0700 folder in the app cache. Run `pkexec /usr/bin/pacman -U --noconfirm <file>` as an argument list (no shell), pkexec found through the existing `package_manager::find_pkexec` and `/usr/bin/pacman` checked with `is_trusted_binary`. Success -> the same "restart to finish" event as today. No pkexec, refused, or pacman busy -> one plain message: "MeedyaDL downloaded the update but could not install it. To finish, run: sudo pacman -U <path>", keeping the file.
- A pacman copy on a channel whose release has no package: Updates page says plainly "This copy was installed from the Arch Linux package, which is published with test (alpha) builds only for now", instead of offering a different format.
- Help: `help/release-channels.md` or `help/getting-started.md` one short paragraph; README downloads table gains Arch only in slice 2 (the release-body download guide is shared by every channel, so a row now would be a dead link on beta/rc/stable).
- Record the alpha-only rule as a new decision ("applied from the principles: never publish what users cannot update"), supersedes nothing; comment on #1504.

### Slice 2 - after the Arch session passes
Drop the `-alpha.` condition, add the Arch row to both download guides in `release.yml` and README. One small commit.

## Tests (pure, CI only)
- Rust: table test for `updater_key` (every bundle type and arch); Pacman never reaches the add-on's install (source check in `updates.rs`, as the project does elsewhere); `pacman_install_args(path)` gives exactly `["-U","--noconfirm",path]`; zstd magic check accepts/refuses; asset patterns include the package on x64 only.
- Shell: new `scripts/release/test_updater_manifest.sh` with a fake `gh` on `PATH` (the script already allows `REPO`/`UPDATER_WORKDIR` overrides for this): (1) published manifest with 10 keys + new package sig -> 11 keys, none lost; (2) package without sig -> warning, no key, run passes; (3) verify on a release with no package expects no pacman key; with sig but missing key -> reported.
- `tools/audit-checks/test_check_updater_manifest_keys.py`: the canonical set now includes `linux-x86_64-pacman`; that key typed into a workflow by hand is reported. The key pattern already allows a `-pacman` ending.
- CI proof on the first alpha: the job log shows makepkg, the identical-program check, the signature; `updater-manifest.sh verify --strict` reports 11 keys.

## What the Opus reviewer must check
- The manifest can only gain keys (seeding untouched; the new row is additive; verify's expected set still comes from published signatures).
- Signing key: only in the one sign step's env; never in the container job, on a command line, or in logs; `--ignore-scripts` kept.
- No new unchecked download: image by digest, npm from the lock file, no `curl`, no `npx <pkg>@<ver>`.
- The pacman path never calls the add-on's install; argument list, absolute paths, private temp folder; no fallback to the AppImage key for a pacman copy.
- Unsigned package can never be uploaded; the alpha gate is on the upload, not just the guide.
- Slice 0 output identical to before (`.deb`, `.rpm`, `.AppImage` and their `.sig`).

## Left for a real Arch machine (#1504 last checkbox)
Install alpha N with `sudo pacman -U`, app starts, dependencies pulled in; diagnostics show "pacman" install kind; in-app update to N+1 raises the password prompt, installs, restart works; refused prompt and a busy pacman give the plain message; desktop entry, `meedyadl://` links and `.meedyadl` file opening; `pacman -R meedyadl-bin` removes cleanly; root can read the downloaded file (home on network drives); pacman's own version order for `_alpha.N` versus a later stable (may warn "downgrading" on alpha to stable; the app's own check uses the Tauri version, so updates still flow).

## Found on the way (not this task; raise as issues)
- `get_updater_platform_key()` says `linux-x86_64` on 32-bit ARM, and on ARM64 asks for bare `linux-aarch64`, which the manifest never has (only `-deb`/`-rpm`), so ARM64 users are likely never shown an app update. `updater_key()` above is the natural fix; separate commit and issue.
- Bundler 2.11 wants custom desktop templates to end `Exec={{exec}}{{exec_arg}}`; ours keeps a literal `%u`, which still works as before. Worth a look, not urgent.
