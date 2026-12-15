---
type: project
title: Third-party licence obligations in MeedyaDL's distribution chain
---

# Third-party licence obligations in MeedyaDL's distribution chain

**There is no offline installer (removed in #1503, 30 Nov 2026).** MeedyaDL's
installers contain only MeedyaDL's own code; the setup wizard downloads engines
and tools on first launch. The project does distribute GPL/LGPL tools through
its `MeedyaSuite/MeedyaSuite-Tools` mirror (mp4decrypt and MediaInfo whenever
MeedyaDL downloads them; MP4Box on Windows, and on macOS and Linux when
Homebrew or apt does not supply it; FFmpeg as a fallback), so the written source
offer in `THIRD_PARTY_NOTICES.md` applies to those copies. The mirror's own
licence duties (keeping the complete source for every build, fixed version
names, its README) are not met yet: #1509.

## Component / licence / obligation matrix

| Component | Licence | What it means if the project distributes it |
|---|---|---|
| GAMDL, votify | MIT | Preserve copyright + permission notice. |
| N_m3u8DL-RE | MIT | Same. |
| MediaInfo | BSD-2-Clause | Preserve copyright + notice. |
| Python / python-build-standalone | PSF (plus bundled libraries) | Preserve all notices. |
| **FFmpeg** (as shipped: BtbN `-gpl` builds) | **GPL** | Notice + complete corresponding source, including the statically built libraries and build scripts. |
| **Bento4 / mp4decrypt** | **GPL-2.0** | Notice + source, or a written offer the project can honour. |
| **MP4Box / GPAC** | **LGPL-2.1** | Notice + source offer; the user must be able to substitute their own copy. |
| **pywidevine** (pip, needed by GAMDL 3.x and votify) | **GPL-3.0-only** | Licence text plus source. |
| **pyplayready** (pip, needed by GAMDL 3.9.x) | **CC BY-NC-ND 4.0** | Non-commercial, no changes: do not redistribute without legal advice. |
| **unplayplay** (pip, needed by votify 1.9.x) | **No licence at all** | All rights reserved: the project must not redistribute it. |
| get_iplayer (planned, M8 / v2.0) | GPL-3.0 | Notice + complete corresponding source. Invoked as a subprocess, so the GPL does not spread into MeedyaDL's code. |
| yt-dlp (planned) | Unlicense | No legal obligation; still credit it. |

Licences were checked on PyPI and GitHub on 30 November 2026.

## What "written offer for source" means in practice

For each LGPL/GPL component the project distributes, it must provide:

1. A `LICENSE` (or `COPYING`) file alongside the binary, with the unmodified
   upstream text.
2. A written offer (today the "Source Offers" appendix of
   `THIRD_PARTY_NOTICES.md`) that states:
   - The component name + the **exact version** we shipped.
   - A URL where the unmodified upstream source for that exact version can be
     downloaded (e.g. `https://ffmpeg.org/releases/ffmpeg-<ver>.tar.xz`,
     `https://github.com/gpac/gpac/releases/tag/v<ver>`,
     `https://github.com/get-iplayer/get_iplayer/releases/tag/v<ver>`).
   - A fall-back contact (the MeedyaDL Issues tracker is fine) where users
     can request a physical copy of the source if the URL ever becomes
     unreachable.
3. The offer must be valid for at least three years from the date of the
   binary distribution. LGPL/GPL standard.

For LGPL specifically, also ensure each LGPL component is shipped as a
**separate executable that the user can substitute** — subprocess invocation
(which we already use for FFmpeg / MP4Box / get_iplayer) satisfies this.

## Reminders for future work

- When adding any component the project would distribute (engine, tool, or a
  pip package an engine pulls in), check its licence **first**. If it is LGPL /
  GPL / MPL / EPL or any other copyleft variant, the obligations above apply as
  soon as the project hosts or ships a copy.
- MIT, BSD, ISC, Unlicense, Apache-2.0 → notice only.
- LGPL → notice + source-offer + user-substitutable binary.
- GPL → notice + complete corresponding source (ship the tarball, or
  written offer).
- AGPL → would add "network use is distribution" — we have none today; if
  we ever add one, flag it for legal review before bundling.

## Per-PR enforcement (#806)

The `Licences` GitHub Actions workflow
(`.github/workflows/licences.yml`) runs on every pull request to `main`
and gates merges on three checks:

1. **ACKNOWLEDGEMENTS.md drift** — `npm run check:acknowledgements`.
   Every direct dep in `Cargo.toml` / `package.json` must be named in
   the inventory. Catches the "added a dep, forgot to update docs"
   failure mode.

2. **Upstream licence string drift** — `npm run check:upstream-licences`.
   Reads each direct Rust crate's licence from `cargo metadata` and
   each direct npm runtime dep's licence from
   `node_modules/<pkg>/package.json::license`; compares against
   `ACKNOWLEDGEMENTS.md`. Catches the "upstream re-licensed between
   MeedyaDL releases" failure mode (most commonly MIT → dual
   MIT/Apache-2.0; rarely the permissive → copyleft flip that would
   be a serious compliance risk).

3. **cargo-deny licence allowlist** — `deny.toml` constrains the
   project to permissive-only licences; cargo-deny enforces this
   against the full transitive tree.

The upstream-string check uses an SPDX-aware normaliser:
`LGPL-3.0+` ≡ `LGPL-3.0-or-later`, `MIT/Apache-2.0` ≡
`MIT OR Apache-2.0`, etc. Whitespace / casing / separator
differences are advisory only (not blocking). A genuine licence
change (e.g. our `lucide-react` MIT entry vs upstream's actual ISC,
which the script caught on first run) is a hard fail.

Run all three checks locally via `npm run check:legal`.

## Two files disagreed, and the wrong one was the summary people read (found + fixed 2026-09)

A September 2026 sweep found that **`ACKNOWLEDGEMENTS.md` declared
mp4decrypt / Bento4 as MIT**. It is not: Bento4 is **GPL-2.0 with a linking
exception**. `THIRD_PARTY_NOTICES.md` already had it right, so two files in the
same repository disagreed, and the short summary people read first was the
wrong one. The same sweep removed a claim that MeedyaDL ships "LGPL-only"
FFmpeg: the Linux and Windows downloads are BtbN `-gpl` builds (see
`get_ffmpeg_url()` in `src-tauri/src/services/dependency_manager.rs`), so every
copy MeedyaDL provides is treated as GPL, and the FFmpeg path setting lets a
user substitute their own.

## Related

- Tracked in #802 (notices) + #806 (per-PR enforcement); offline installer
  removed in #1503; mirror duties in #1509.
- [[project-never-worked-pattern]], [[project-comment-accuracy-hazard]] — the
  general pattern this "two files disagreed, the wrong one got read" defect
  belongs to.
- Audit reference: `ACKNOWLEDGEMENTS.md` (component table),
  `THIRD_PARTY_NOTICES.md` (verbatim notices + source offers),
  `src/components/help/HelpViewer.tsx` (in-app About → Open Source
  Acknowledgements), `.github/workflows/licences.yml` (per-PR enforcement),
  `scripts/check-acknowledgements.mjs` (drift check),
  `scripts/check-upstream-licences.mjs` (string-drift check),
  `src-tauri/src/commands/legal.rs` (embedded-file IPC).
