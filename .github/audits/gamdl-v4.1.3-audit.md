<!-- Copyright (c) 2024-2026 MeedyaSuite. MIT licence. -->
# GAMDL 4.1.3 Audit — 30 Nov 2026

**Verdict: can be tried (opt-in, still untested on real downloads); nothing is refused; the recommended version stays 3.9.1. No MeedyaDL code change is needed.** GAMDL 4.1.3 fixes a rare hang during downloads that use the wrapper.

**This is a reading of source code. Nothing was run, no GAMDL code was executed, and the hang was not reproduced.**

**Source read:** the full `v4.1.2..v4.1.3` diff of glomatico/gamdl (one commit, `ad6519f`), the diff of its decryption library Temari between the two revisions GAMDL pins (`884bc41..1e887b0`), PyPI's data and file lists for 4.1.2 and 4.1.3, the 4.1.3 source package compared with the git tag (it matches, including the Temari pin), and MeedyaDL `alpha` at `8e479439`. On 30 Nov 4.1.3 was the latest release on PyPI and the newest tag.

Plain words used below. **Wrapper:** a separate program, usually run in Docker, that signs in to Apple Music and lets GAMDL fetch the formats that need that sign-in. **Temari:** GAMDL's own library that unlocks wrapper downloads, built into GAMDL's compiled part.

## What changed

| Change | Effect on MeedyaDL |
| --- | --- |
| Python code: only the version string. | None. |
| Command-line options, settings, output and error messages: no change. `api/wrapper.py` is untouched. | The wrapper rule is the same as 4.1.2: Wrapper v2 1.0.0 or any newer finished 1.x, with the same refusal message. |
| The Temari pin moves to `1e887b0`, whose program change is in its pool of worker threads. | Fixes the hang below. |
| The CI version check, change log, one reformatted test and lock files. | None. |

## The hang

- A worker marked a batch finished and woke the waiting thread without holding the waiter's lock, and the wait has no time limit. The wake-up could arrive between the waiter's check and its wait, which then never ended. Other work queues behind it, so the whole GAMDL run stalls. Upstream's change log: "lost-wakeup race in the native worker pool that could stall concurrent streams indefinitely." The fix also tidies shutdown and the tracking of each worker's batch.
- **Who is affected:** only downloads through the wrapper. Temari is used only when the wrapper supplies what is needed to unlock a song (`stream/streamer.py`, `get_context`; `native/src/decrypt.rs`, `temari::decrypt_par`). Cookie and Widevine downloads and the built-in key path do not use it.
- **Affected versions:** 4.1.0, 4.1.1 and 4.1.2 all pin the faulty `884bc41`. 4.0.2's package description names no Temari.
- In MeedyaDL a hit would show as a stalled download: after at least 30 minutes without output on GAMDL 4 the attempt is marked failed, and the stuck run can hold "Queue finished" back for up to an hour. How often the hang happens is not known.

## Packages (PyPI, 30 Nov 2026)

The same six files as 4.1.2: `cp310-abi3` wheels for macOS universal2, Linux x86_64, Linux aarch64, Windows x64 and Windows ARM64, plus the source package. Still no 32-bit ARM Linux wheel. `requires_python` (`>=3.10`) and `requires_dist` are identical. **No platform ceiling changes** (Linux ARMv7 3.8.1, Windows ARM64 3.8.5). The compiled wheels were not inspected.

## What MeedyaDL does with 4.1.3 (read from the code)

- Installed only on purpose, through the specific-version box, shown as "Untested". Refused on Windows on ARM and Linux ARMv7 by their platform ceilings.
- People already on GAMDL 4 are offered it by the update check; people on 3.x are not.
- No wrapper warning from 4.1.0, 4.1.1 or 4.1.2. From 4.0.2 the warning and question appear (D-004).
- Driven as GAMDL 4 with the version 1 wrapper sign-in; any finished 1.x wrapper is accepted. A test row for 4.1.3 pins this.

## Decisions

- 4.1.0, 4.1.1 and 4.1.2 stay allowed; the fix is only mentioned in the documents (`docs/decisions/D-029`; see also D-002 and D-012).
- `maximum_tested_version` and `recommended_version` stay 3.9.1: no GAMDL 4 has been run on a real machine (#1460).

## Not checked, stated plainly (real machine, issue #1460)

- That a wrapper download on 4.1.3 finishes without stalling: ALAC or Atmos through Wrapper v2 1.0.x, a large album or playlist, on x86-64 and on ARM64 Linux.
- That the compiled wheels contain the fixed code.
- That cookie downloads are unchanged.
- 4.1.3 is the GAMDL 4 release that test should use. The lists in the 4.1.0, 4.1.1 and 4.1.2 audits still apply.
