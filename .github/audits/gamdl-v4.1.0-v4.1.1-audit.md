<!-- Copyright (c) 2024-2026 MeedyaSuite. MIT licence. -->
# GAMDL 4.1.0 and 4.1.1 Audit — 22 Nov 2026

**Verdict: both can be tried (opt-in, still untested on real downloads); nothing is refused; the recommended version stays 3.9.1.** The big change is not in GAMDL's own code. 4.1 works only with a new, rewritten wrapper (Wrapper v2 1.0.0), and MeedyaDL had to change how it talks to the wrapper.

**Source read:** the full `v4.0.2..v4.1.1` diff of glomatico/gamdl, and the `1.0.0` tag of glomatico/wrapper-v2 (read, never run). Nothing here comes from a real download. Upstream's own release notes were used only as a guide; every claim below was checked in the source.

Plain words used below. **Wrapper:** a separate program, usually run in Docker, that signs in to Apple Music with the person's Apple ID and lets GAMDL fetch the formats that need that sign-in. **Pre-download check:** the quick checks MeedyaDL runs just before starting, which show a yellow warning when something is wrong.

## Which wrapper each GAMDL needs

| GAMDL | Wrapper it needs | What MeedyaDL sends | Sign-in from Settings |
| --- | --- | --- | --- |
| 3.0 to 3.5.x | the old wrapper (v1) | account address, decryption address, playlist address (3.1+) | none |
| 3.6 to 3.8.1 | Wrapper v2 0.0.1 | the wrapper address | `/login`, `/login/2fa` |
| 3.8.2 to 4.0.x | Wrapper v2 0.0.2, exactly | the wrapper address plus a decryption host and port | `/login`, `/login/2fa` |
| 4.1.0 and newer | Wrapper v2 1.0.0, exactly | the wrapper address only | `/session/login`, `/session/challenge` |

The three versions live in `[gamdl.wrapper_requirements]` in `src-tauri/tool-versions.toml`, so a later pairing is a one-file change.

## What changed upstream, and what it means for MeedyaDL

| Change | Effect on MeedyaDL | Done |
| --- | --- | --- |
| The decryption options `--wrapper-decrypt-host` and `--wrapper-decrypt-port` are gone (no alias). | **Every wrapper download on 4.1 would have failed** with "No such option": MeedyaDL always sent them once the automatic decryption address (#1433) could be worked out. Cookie downloads were unaffected. | Commit `823f4e88` stops sending them from 4.1.0 (`GamdlFeature::WrapperSessionApi`; `WrapperDecryptHostPort` now means 3.8.2 to 4.0.x only). |
| GAMDL requires Wrapper v2 1.0.0 exactly, and reads the wrapper's `/info` first (version, protocol 1, a supported processor type and matching profile, client-side decryption). | A 0.0.x wrapper or a mismatched profile stops the run. | Commits `76bc3cfb`, `b66f9fb8`: the pre-download check asks `/health`, then `/info`, then `/session` and says which of these is wrong in plain words. |
| The wrapper's sign-in routes changed (`/me`, `/login`, `/login/2fa` are gone; sign-in is `/session/login`, a code goes to `/session/challenge`, and a wrong password comes back as HTTP 502 with a code, not 401). | The Settings sign-in for the old wrapper would not work. | Commit `c0cb3b32` adds sign-in for 1.0.0 from Settings. MeedyaDL never reads the wrapper's account credentials route. |
| `--wrapper-url` default changed: 4.1.0 looks on port 80 (`http://127.0.0.1`), 4.1.1 on port 8080 (`http://127.0.0.1:8080`, the port the new Docker setup publishes). This is the ONLY difference between 4.1.0 and 4.1.1 in the source (plus version strings and tests). | MeedyaDL always passes the address when the wrapper is on, so the default never reaches a MeedyaDL user. | Commit `ca3e8562`: an empty Wrapper URL box now means automatic (port 80 for GAMDL up to 4.0.x, 8080 from 4.1; settings version 14 empties the box for anyone still on the old untouched default). Commit `5b876d35` shows the Wrapper settings that match the installed GAMDL. |
| GAMDL 4.1 hides the real wrapper problem. With tracebacks off (MeedyaDL always sends `--no-tracebacks`) a wrong-version wrapper shows only "Apple Music or wrapper request failed (HTTP 404)" or "Unexpected Apple Music or wrapper API response", and "not signed in" shows "Authentication failed (check cookies or wrapper login)". | Before this change those looked like "content may have been removed from Apple Music". | Commits `db834f13`, `022aa687`: MeedyaDL works out the cause itself by asking the wrapper, and sorts these messages as wrapper problems. |
| A wrapper update changes which GAMDL it works with, and the other way round. | A person offered GAMDL 4.0.2 to 4.1.1 (the update check already offers it) could break wrapper downloads without being told. | Commit `f672a4f9` warns, and asks first, before a GAMDL update that needs a different wrapper. |
| `rip` now treats any argument that does not start with `http://`, `https://` or `isrc:` as the path of a file of links, read before sign-in. | MeedyaDL is already safe: it refuses any link not starting `http://` or `https://`, never passes `isrc:`, and every option value follows its flag. | A test guards against a future value being sent without its flag. |
| Decryption moves into GAMDL itself (a new native library, `temari`); the wrapper no longer decrypts. | No MeedyaDL surface. MeedyaDL never parses or runs this. | None needed. |
| No change to lyrics, cover art, tags, filename templates, the database, progress or error line shapes, or exit codes. | None. | None needed. |

## Wheels (checked live against PyPI on 22 Nov 2026)

| Platform | 4.0.2 | 4.1.0 | 4.1.1 |
| --- | --- | --- | --- |
| macOS (universal2) | yes | yes | yes |
| Linux x86_64 | yes | yes | yes |
| Linux aarch64 | yes | yes | yes |
| Linux ARMv7 | no | no | no |
| Windows x64 | yes | yes | yes |
| Windows ARM64 | yes | yes | yes |

All are `cp310-abi3` wheels plus the source package (six files each). Python requirement unchanged (`>=3.10`); Python dependencies and the `widevine` and `playready` extras are identical to 4.0.2 (checked in the PyPI metadata). The new native library needs a C compiler only when building from source, which the install flag `--only-binary` prevents. **No platform ceiling changes:** Linux ARMv7 stays at 3.8.1 (no wheel). Windows ARM64 stays at 3.8.5: GAMDL's own wheel exists, but the dependency limit on `cryptography` that forced the ceiling is unchanged.

## Decision about 4.1.0

**Not refused.** Recommended answer to decision D1 (awaiting the maintainer's answer in #1459). 4.1.0 differs from 4.1.1 only in the address it looks at when nobody says one; MeedyaDL always says one, so through MeedyaDL it behaves exactly like 4.1.1. A red "Known Issue" badge would be a false alarm, and the update check offers only the newest release anyway. If MeedyaDL ever stops always sending the address, revisit. If the maintainer answers yes, the only change is one `KNOWN_BAD_VERSIONS` entry (4.1.0, fixed in 4.1.1); everything else already exists. The answer will be recorded in `docs/decisions/` either way.

**Note added 27 Nov 2026:** the maintainer has since decided this: 4.1.0 is not refused (`docs/decisions/D-002-gamdl-4-1-0-not-refused.md`; `D-012` later says the same for 4.1.0 and 4.1.1). The paragraph above is kept as written at the time.

## What MeedyaDL changed (commits on `work-in-progress`)

| Commit | What |
| --- | --- |
| `823f4e88` | Stop sending the removed decryption options on 4.1+; the wrapper-era table. |
| `76bc3cfb` | Pre-download check for Wrapper v2 1.0.0. |
| `b66f9fb8` | Order-independent tests; corrected wrapper-version notes. |
| `c0cb3b32` | Sign in to Wrapper v2 1.0.0 from Settings. |
| `db834f13` | Tell wrapper problems from missing content on GAMDL 4.x. |
| `022aa687` | Fixes from review of the above. |
| `f672a4f9` | Warn before a GAMDL update that needs a different wrapper. |
| `ca3e8562` | Empty Wrapper URL means automatic (settings v14). |
| `5b876d35` | Settings show the Wrapper section matching the installed GAMDL. |

The numbers in `tool-versions.toml` are unchanged on purpose: `maximum_tested_version` and `recommended_version` stay 3.9.1 because making GAMDL 4 routine is issue #1438. Only comments were added there.

## Not checked, stated plainly

- No real download ran on 4.1.0 or 4.1.1, and no real Wrapper v2 1.0.0 was run. All of the above is from source and package lists.
- The exact text GAMDL 4.1 prints for real unlocking or wrapper failures is unknown beyond the short messages read in source; MeedyaDL works out wrapper causes itself because the long text is hidden.
- That the wrapper's saved sign-in comes back by itself after a restart (GAMDL asks it to) was read, not seen.
- Windows ARM64 on 4.x was not installed anywhere.

## Follow-ups (real machine, issue #1460)

1. GAMDL 4.1.1 with a Wrapper v2 1.0.0 built from the maintainer's own app file, on each platform: one album with the wrapper on, one with cookies.
2. Sign in from Settings, including a two-step code, and a wrong password.
3. The pre-download check with: no wrapper running, an old 0.0.2 wrapper, and a signed-out 1.0.0 wrapper.
4. A GAMDL update from 4.0.2 to 4.1.1 with a 0.0.2 wrapper: the warning appears and Update asks first.
5. Whether Windows on ARM can run 4.x at all (the widevine extra needs no `cryptography`).
6. Record what GAMDL 4.1 actually prints for real unlocking failures, then sort them.
