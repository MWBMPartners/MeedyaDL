<!-- Copyright (c) 2024-2026 MeedyaSuite. MIT licence. -->
# GAMDL 4.1.2 Audit — 27 Nov 2026

**Verdict: can be tried (opt-in, still untested on real downloads); nothing is refused; the recommended version stays 3.9.1.** GAMDL 4.1.2 changes one thing: it accepts any finished Wrapper v2 release numbered 1.x, not only 1.0.0. MeedyaDL expected exactly 1.0.0 for all of 4.1, so it had to change.

**Source read:** the full `v4.1.1..v4.1.2` diff of glomatico/gamdl (one commit, `f7f00a02`), the PyPI metadata and file lists for 4.1.1 and 4.1.2, and the `1.0.0..1.0.1` change list, change log and selected file differences of glomatico/wrapper-v2. **Read only: nothing was run against a real wrapper or a real download.**

Plain words used below. **Wrapper:** a separate program, usually run in Docker, that signs in to Apple Music with the person's Apple ID and lets GAMDL fetch the formats that need that sign-in. **Pre-download check:** the quick checks MeedyaDL runs just before starting, which show a yellow warning when something is wrong. **Finished release:** a version such as 1.0.1, as opposed to a test release such as 1.0.1-rc.1.

## Which wrapper each GAMDL needs

| GAMDL | Wrapper it accepts |
| --- | --- |
| 3.0 to 3.5.x | the old wrapper (v1) |
| 3.6 to 3.8.1 | Wrapper v2 0.0.1 |
| 3.8.2 to 4.0.x | Wrapper v2 0.0.2, exactly |
| 4.1.0 and 4.1.1 | Wrapper v2 1.0.0, exactly |
| 4.1.2 and newer | any finished Wrapper v2 1.x (1.0.0 or newer, below 2.0.0) |

How MeedyaDL sends options and signs in is the same for the whole of 4.1: see the [4.1.0 and 4.1.1 audit](gamdl-v4.1.0-v4.1.1-audit.md). The versions live in `[gamdl.wrapper_requirements]` in `src-tauri/tool-versions.toml`; `v2_session_any_1x_from` says where the newer rule starts. A GAMDL release newer than any looked at follows the newest rule until somebody audits it.

## What changed in GAMDL, and what it means for MeedyaDL

| Change | Effect on MeedyaDL |
| --- | --- |
| The wrapper's version must fully match `1\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)` instead of equalling "1.0.0". Nothing is trimmed. Protocol, processor type, profile and the other `/info` checks are unchanged. | MeedyaDL's rule `StableOneX` matches the same text. |
| The refusal now reads "Unsupported Wrapper v2 version: X. Gamdl requires Wrapper v2 >=1.0.0,<2.0.0." | Already sorted as a wrapper version mismatch; a test pins it, bare and behind a label or song title. |
| Version numbers, change log, read-me, upstream tests and CI. | None. |

`src/gamdl/api/wrapper.py` is the only program file that changed apart from the version number. No command-line, settings, output or error-label change.

## What changed in the wrapper (1.0.1, from its change log and file list)

- Fixes the identity a **new** installation presents when signing in for the first time. Existing identities and saved sign-ins are kept. The wrapper's makers report live sign-in checks on x86-64 only; ARM64 is unverified by them.
- Fixes a start-up crash on ARM64 on some Linux hosts (the change log names Debian 13), by replacing one Android system file; the two profile files drop an unused whole-archive checksum and the ARM64 profile records the new file's checksum.
- The change log says the x86-64 runtime and the web/internal protocol are unchanged. The file list shows no change to the Docker compose file; in `src/http.rs` the difference shown is a comment.

## Wheels (checked against PyPI on 27 Nov 2026)

4.1.2 publishes the same six files as 4.1.1: `cp310-abi3` wheels for macOS universal2, Linux x86_64, Linux aarch64, Windows x64 and Windows ARM64, plus the source package. Still no 32-bit ARM Linux wheel. `requires_python` (`>=3.10`) and `requires_dist` are identical. **No platform ceiling changes** (Linux ARMv7 3.8.1, Windows ARM64 3.8.5), and nothing was added to the refused list.

## Decisions

- 4.1.0 and 4.1.1 stay allowed although they cannot use wrapper 1.0.1; the update to 4.1.2 is offered and messages point to it (`docs/decisions/D-012`; see also D-002).
- The update warning keeps decision D-004 (warn and ask, block nothing).
- Moving the Docker build kit to wrapper 1.0.1 (D-010, D-011) is separate work in another repository and is not covered here.

## What MeedyaDL changed (#1483, on `work-in-progress`)

| Commit | What |
| --- | --- |
| `855f1ccd` | The rule: which wrapper versions each GAMDL accepts. |
| `fad59909` | Error advice names what the installed GAMDL accepts. |
| `efca5cda` | The pre-download check follows the rule; 4.1.0 and 4.1.1 meeting a newer 1.x wrapper are told to update GAMDL or go back. When the GAMDL version cannot be told, any finished 1.x passes. |
| `501d3c08` | The update warning appears only when the new GAMDL may not take the wrapper. |
| `91150df1` | Settings say which versions are accepted. |
| `fc6e709b` | The smoke-test script's rule follows the GAMDL under test. |

The older sign-in version check for GAMDL 3.8.2 to 4.0.x (exactly 0.0.2) is unchanged.

## Not checked, stated plainly

- No real download ran on 4.1.2, and no real wrapper (1.0.0 or 1.0.1) was run or built.
- The wrapper's two fixes are the wrapper makers' claims; neither was reproduced.
- Not every wrapper source file was read: the differences were read for the change log, the example settings file, the Dockerfile, the two profiles and the web file only.
- Windows ARM64 was not installed anywhere.

## Follow-ups (real machine, issue #1460)

1. GAMDL 4.1.2 with a 1.0.1 wrapper built from the maintainer's own app file: a first-time sign-in on a new set-up, and an existing data folder carried over from 1.0.0.
2. GAMDL 4.1.1 with a 1.0.1 wrapper: the warning names 4.1.2.
3. The update from 4.1.1 to 4.1.2 asks nothing; from 4.0.2 with a 0.0.2 wrapper it asks.
4. The list in the 4.1.0 and 4.1.1 audit still applies.
