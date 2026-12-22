<!-- Copyright (c) 2024-2026 MeedyaSuite. Licensed under the MIT License. -->

# Audit checks

Cross-source consistency checks for MeedyaDL. Each script validates that one
part of the codebase still agrees with another part that the Rust/TypeScript
compilers **cannot** check for you — the "code references something that
doesn't exist in another source" bug class.

`check_build_secrets.py` stretches that remit slightly: it compares the code
against the release workflow rather than against another piece of code. It
belongs here anyway, because it catches the same underlying shape — two things
that must agree, with nothing to notice when they stop.

They are invoked by the **PR Security Checks** workflow
(`.github/workflows/pr-security.yml`) on every pull request, and are runnable
locally with no dependencies beyond Python 3 (the TOML is parsed with
targeted regex, so no `tomllib`/`tomli`/venv is needed).

| Script | What it validates | Analogous bug class |
| --- | --- | --- |
| `check_ipc_commands.py` | Tauri IPC contract: every `#[tauri::command]` is registered in `lib.rs`'s `generate_handler![]`, and every frontend `invoke('x')` targets a registered command. | A button that calls a command the backend never registered → runtime "command not found". |
| `check_codec_registry.py` | `codecs.toml` integrity: every meta-codec `resolves_to` target is a real codec section, every audio `services.gamdl` flag is a real `SongCodec` variant, and every video `services.gamdl` flag is a real `VideoCodec` variant (each enum's own `rename_all` mode is read from the source, since `SongCodec` is kebab-case but `VideoCodec` is lowercase-with-no-dashes). | A renamed/removed codec leaving the registry pointing at nothing → download fails. |
| `check_user_agent.py` | Outbound User-Agent consistency: every `.header("User-Agent", ...)` / `.user_agent(...)` call site uses one of the four named identities in `utils/http_client.rs` — `APP_USER_AGENT`, `SAFARI_MACOS_USER_AGENT`, `browser_user_agent()` or `full_user_agent()` — never a hand-typed string literal. | A new call site hardcoding its own UA string, silently drifting out of sync with the app version (the MusicBrainz `"MeedyaDL/0.6"` defect this check exists to prevent recurring). |
| `check_tauri_version_sync.py` | The Tauri npm package and the Tauri Rust crate agree on major.minor, read from whatever `package-lock.json` and `Cargo.lock` are actually at this commit. | A version bump touching only one of the two lock files → `tauri build` refuses the mismatch and every platform build fails at once (the v1.10.5 incident). |
| `check_build_secrets.py` | Every build-time value the app reads — `option_env!("NAME")` in Rust, `import.meta.env.VITE_NAME` in the frontend — reaches EACH of the three build steps in `release.yml` that actually compile/bundle the app (Windows/Linux x64+ARM64, macOS, and ARMv7 each have their own `env:` block), either as a key in that step's own block or via a `$GITHUB_ENV` export earlier in the same job — or is listed in the script as deliberately not needed. It also compares every `secrets.NAME` a WORKFLOW reads (such as the macOS signing secrets) with the noted list in `workflow_secrets.txt`, in both directions (#1171); it cannot tell whether a secret has a value on GitHub. | A finished feature shipping completely inert because its value was never wired into the release build — or wired into only SOME of the three build steps, which ships it working on some platforms and silently inert on others. The app treats "absent" as "not configured" and says nothing, so nothing fails and nobody notices — three features were in exactly that state, none ever having worked once (#1161, #1162, #1163). |
| `check_help_topics.py` | Help docs: every `help/<id>.md` file has a line in `HELP_TOPIC_MANIFEST` (`helpTopics.ts`) and vice versa; every in-app deep link (`helpTopic="..."`, `navigateToHelp('...')`) and every help-page-to-help-page link points at a real page; no GitHub-only emoji shortcode (`:rocket:`) that would show as literal text in the app; every translated page has an English original. | The in-app Help and the help files used to be two hand-typed copies of the same words, kept in sync by hand — and #949 was the moment they disagreed somewhere a user could see it (the two copies named different "coming soon" versions). The hand-typed copy is gone, but a file and the app's list of pages are still two sources that have to agree. |
| `check_i18n.py` | Translation catalogue: every `public/locales/<lang>/translation.json` has exactly the same keys as `en`'s, no translated value is an empty string, and every `{{placeholder}}` in the English value is present in every translation. Also reports (informationally, not as a fault) how many keys nothing in `src/` looks up yet, and what fraction of `src/components/**/*.tsx` calls `useTranslation()`. | A key added in English only, or a translator's edit that drops a `{{count}}` or leaves a value blank, renders correctly in English and wrong (a raw key, a blank line, or a literal `{{count}}`) in every other language — the class of bug nobody on an English-language dev machine would ever see. |
| `check_comment_paths.py` | Every file path mentioned in a Rust/TypeScript/JavaScript/Python/GitHub-Actions-workflow comment (starting with a real top-level directory of this repo — `src/`, `src-tauri/`, etc.) actually exists on disk. | A file gets renamed or moved and every comment that used to point at it keeps pointing at the old name forever — nothing about renaming a file touches the text of a comment sitting in some other file. An audit found eleven of these at once, none caught until someone happened to re-read the comment; a later review found the same fault in a workflow file's comment, which this script hadn't been reading at all. |
| `check_concurrency_claims.py` | Every comment containing the word "parallel" or "concurrently" sits inside (or immediately above) a block of code that actually contains one of `join!`, `join_all`, `try_join`, `spawn`, `Promise.all`, `allSettled`. Deliberately a rough heuristic — see the script's own docstring — with a documented `EXCEPTIONS` list for claims that are true but whose mechanism lives elsewhere. | A comment claiming two things happen at the same time when the code actually awaits them one after another — in Rust, a future does nothing until it is polled, so building two futures and awaiting each in turn is sequential no matter what a comment says. An audit found five of these, including one where the futures actually were built together but then awaited one at a time immediately below. |
| `check_settings_reach_backend.py` | Every field in `pub struct AppSettings` that the app lets someone change (`useSettingsField('x')` or an `x:` key inside an `updateSettings({...})` call) is either read somewhere in `src-tauri/src` (a `.x` token outside `models/settings.rs` itself), or listed in the script's `FRONTEND_ONLY` dictionary with a checked, honest reason (the theme, the UI language, and other things genuinely acted on by the frontend alone). | A setting with a working UI control, that saves correctly, round-trips through the store perfectly, and changes nothing — because nothing downstream ever reads the value. This is exactly the shape the video "resolution fallback" list turned out to be: it looked exactly as meaningful as every setting next to it. |
| `check_settings_defaults.py` | The starting settings in the page (`DEFAULT_SETTINGS` in `settingsStore.ts`) still match the app's own (`AppSettings::default()` in Rust) — same values, and nothing missing that the page's type says is required. Enum values are compared by what serde actually calls them, read from the enum's own attributes, not guessed from the spelling. Anything it cannot compare honestly is named at the end of a clean run, so "OK" never silently means "half of them were skipped". | The same list written down twice drifted, and nobody was comparing them. Three values disagreed — and two of the three were exactly the values a settings upgrade step exists to REPAIR, so pressing "Reset" and then "Save" put somebody straight back onto file name patterns that let two playlists with the same name overwrite each other's file (#545, #552). The page's copy also had no settings version number, so a reset-then-save wrote version zero and re-ran every upgrade step at the next launch. |
| `check_updater_manifest_keys.py` | No workflow file names an updater platform key (`linux-x86_64-deb`, `darwin-aarch64`, …) in code. The one and only list of them is `manifest_rows()` in `scripts/release/updater-manifest.sh`, which both the release workflow and the manual repair tool call. **Every** key found in a workflow is reported, not only unfamiliar ones — and an empty or unreadable `manifest_rows()` is itself a finding, so the check says when it has stopped being able to check anything. | The list of machines the app can offer an update to was typed out by hand in three places at once. Six Linux `.deb`/`.rpm` entries were added to one of them; the repair tool would have deleted those six working update paths from any release it was pointed at, and the checker beside it would have called the result "complete" — because that checker's idea of complete came from the same six hand-written names as the thing it was checking. A machine missing from that file is never offered an update, quietly, with nothing failing anywhere. |
| `check_polish.py` | The maintainer's rule "nothing may look unfinished, careless or AI-made", as far as a script can see it without a browser: no placeholder addresses, "coming soon", issue numbers or old version notes where people can see them; one name and version across the build files, and the installer's publisher (MeedyaSuite), homepage (the repository) and one description across `package.json`, `Cargo.toml`, `tauri.conf.json` and the Linux desktop entry; each screen names the native window; icons at every size; a fallback for an unknown page; a crash screen with plain words and a Reload button; exactly one `<h1>` per screen, no heading inside a button, a name on every icon-only button; no `console.log`/`console.debug`/`debugger`/`dbg!`/`println!` in shipped code; no drafts, backups, Word or test files in `public/`, `help/` or bundled resources, and no file in `public/` that nothing uses; the bundle-size warning not silenced, and the Help, Updates and Settings pages still loaded on demand; no `href="#"` or empty handlers; every "Settings > Tab > Section" names a real place (read from the tab files themselves); no claim of a feature whose code is missing (a short hand-kept map: BPM, cloud upload, Spotify for everyone); no message naming the hidden developer unlock; and ratchets -- counts that may only go down -- on hand-made `<button>`/`<select>`/`<input>`, pixel font sizes, non-token corner rounding, toasts whose message is the raw error ("Failed to X: ${error}") and three full stops ("...") in on-screen text. It runs before every push (see "The pre-push hook" below). **It quotes the patterns it hunts for, and so do its test, this README and the hook; it lists all four in `EXEMPT_FILES` so it can never report itself.** | Text, settings places and claims that look finished in the code and read as unfinished, false or broken to the person using the app -- the 2026-10 polish audit found about forty, and none was caught by any other check. |
| `check_capabilities_open_path.py` | `src-tauri/capabilities/*.json` grants the page no permission to open arbitrary files (`opener:allow-open-path`, `opener:default`, any `opener:` open-path permission) and no notification permission other than `notification:allow-is-permission-granted`. Only the `permissions` lists are read, string or object form. An unreadable capabilities file is itself a finding. | The page used to hold `opener:allow-open-path` scoped to `**`, which on Windows meant anything running in the page could run any file. Opening now goes through the `open_downloaded_file` command; nothing else stopped the grant being quietly added back. |
| `check_decision_register.py` | The decision register in `docs/decisions/`: file names `D-NNN-slug.md`, no number used twice, each record's title number and required fields, one well-formed index row per record linking to the right file, and supersessions that point both ways. Records are never edited, so a forward link may live in the earlier record, in the index row's status, or in the index's "Forward links" section. Shape only; whether a decision is still true needs a person. | A record said to replace another that nothing points back to, an index missing a record, or a number reused. The shared starter check expects other file names and a different title and so cannot run here (#1484, #1523). |
| `check_gamdl_locks.py` | The GAMDL file lists in `src-tauri/gamdl-locks/`: every version the app installs by itself has one; none exists for a refused release; the index and the files match; lists hold only exact pins and fingerprints; each covers its computers for the Python MeedyaDL downloads; the wheel MeedyaDL ships matches its fingerprint. | A new recommended version released without a list (every install of it would then stop and ask), or a list edited by hand so it no longer pins what is installed. |
| `check_gh_json_fields.py` | Workflows that read `gh ... --json` and would treat a MISSING field as an ordinary answer: the error thrown away (`2>/dev/null`, `|| true`), a stand-in value (`// false`), a value compared with no non-empty test, fields read through `jq` with no presence test, or a Python call whose result is never checked. A line is accepted on purpose with `# gh-json-ok: <reason>`. Reads text only; does not ask `gh` which fields exist, and does not read `scripts/`. | The next removal of a `gh` field turning a security step into a quiet green "nothing to do" (#1135, #1137). |

## Running locally

```bash
# Advisory (always exits 0; prints any findings) — what a quick check looks like
python3 tools/audit-checks/check_ipc_commands.py
python3 tools/audit-checks/check_codec_registry.py
python3 tools/audit-checks/check_user_agent.py
python3 tools/audit-checks/check_tauri_version_sync.py
python3 tools/audit-checks/check_build_secrets.py
python3 tools/audit-checks/check_help_topics.py
python3 tools/audit-checks/check_i18n.py
python3 tools/audit-checks/check_comment_paths.py
python3 tools/audit-checks/check_concurrency_claims.py
python3 tools/audit-checks/check_settings_reach_backend.py
python3 tools/audit-checks/check_settings_defaults.py
python3 tools/audit-checks/check_updater_manifest_keys.py
python3 tools/audit-checks/check_polish.py
python3 tools/audit-checks/check_capabilities_open_path.py
python3 tools/audit-checks/check_decision_register.py
python3 tools/audit-checks/check_gamdl_locks.py
python3 tools/audit-checks/check_gh_json_fields.py

# Strict (exits 1 on a high-severity finding) — handy in a pre-push hook
python3 tools/audit-checks/check_ipc_commands.py --strict
python3 tools/audit-checks/check_codec_registry.py --strict
python3 tools/audit-checks/check_user_agent.py --strict
python3 tools/audit-checks/check_tauri_version_sync.py --strict
python3 tools/audit-checks/check_build_secrets.py --strict
python3 tools/audit-checks/check_help_topics.py --strict
python3 tools/audit-checks/check_i18n.py --strict
python3 tools/audit-checks/check_comment_paths.py --strict
python3 tools/audit-checks/check_concurrency_claims.py --strict
python3 tools/audit-checks/check_settings_reach_backend.py --strict
python3 tools/audit-checks/check_settings_defaults.py --strict
python3 tools/audit-checks/check_updater_manifest_keys.py --strict
python3 tools/audit-checks/check_polish.py --strict
python3 tools/audit-checks/check_capabilities_open_path.py --strict
python3 tools/audit-checks/check_decision_register.py --strict
python3 tools/audit-checks/check_gamdl_locks.py --strict
python3 tools/audit-checks/check_gh_json_fields.py --strict
```

## The pre-push hook

`tools/hooks/pre-push` runs eleven checks, all with `--strict`, before each
`git push`, and refuses the push if any finds something: `check_polish.py`,
`check_build_secrets.py`, `check_codec_registry.py`, `check_gamdl_locks.py`,
`check_help_topics.py`,
`check_i18n.py`, `check_ipc_commands.py`, `check_settings_defaults.py`,
`check_tauri_version_sync.py`, `check_updater_manifest_keys.py` and
`check_user_agent.py`. The three slower checks (`check_comment_paths.py`,
`check_concurrency_claims.py`, `check_settings_reach_backend.py`) and
`check_capabilities_open_path.py` are left to the pull-request workflow.

**Each clone installs its own hook, once:** git never copies hooks between
clones (they live inside `.git`, which is not pushed or pulled).

```bash
./tools/install-hooks.sh
```

The installer writes a two-line hook that runs the repository's
`tools/hooks/pre-push`, so later changes to the checks apply without
installing again. It honours `core.hooksPath`, and it will not overwrite a
pre-push hook it did not write. The hook checks the files in your working
folder, so a change you have not committed counts too. In an emergency,
`git push --no-verify` skips it -- say so in the pull request.

## Conventions

- **Findings are printed as `  • path:line — message` bullets.** The
  workflow greps for the `•` bullet to decide whether to surface a section in
  the PR comment, so keep that prefix if you add findings.
- **Print a `### ` heading line before the bullets.** This is not decoration,
  and getting it wrong is silent. `pr-security.yml` extracts a check's output
  with `grep -A100 '###'` before handing it to `add_section`, which skips an
  empty body without counting it. A script that prints bullets but no `###`
  line has **every finding discarded, with nothing reporting that it
  happened** — the check appears to run, passes, and tells you nothing.

  All four original scripts did this, but nobody had written it down, so the
  fifth (`check_build_secrets.py`) was added without one and was quietly
  useless until a review caught it. If you add a check, reproduce a real
  finding and confirm it survives the pipeline:

  ```bash
  OUT=$(python3 tools/audit-checks/your_check.py 2>&1)
  echo "$OUT" | grep -q '•' && [ -n "$(echo "$OUT" | grep -A100 '###')" ] \
    && echo "finding survives" || echo "finding would be DISCARDED"
  ```
- **Zero findings on a clean tree is mandatory.** These are precision tools,
  not lint nags — a check that cries wolf on day one gets ignored. Add a
  negative test (inject the drift, confirm it's caught, revert) when you add
  or change a check.

  Better still, make that negative test a file anyone can run, so it keeps
  proving itself rather than being done once and forgotten. Six exist (the
  PR workflow runs all of them in a blocking "Audit-check self-tests" step, so
  a new `test_*.py` here is picked up automatically):
  `check_user_agent.py --self-test` (fixtures inside the script itself),
  `test_check_updater_manifest_keys.py` (a separate file that builds small,
  deliberately-broken fake repositories and runs the real check against them
  as a subprocess), and `test_check_comment_paths.py` (pins which paths
  count as a `vX.Y.Z` placeholder, so the one rule that lets that check
  skip something cannot quietly widen again — its first version skipped
  real names like `src/API.Client.ts`), and `test_check_build_secrets.py`
  (pins when an export earlier in the job really reaches a build step — its
  first version counted commented-out exports and ones in steps that never
  run). A check nobody has ever seen fail is not evidence of
  anything — from the outside, "caught nothing because there was nothing" and
  "caught nothing because it stopped looking" print the same tick.

  ```bash
  python3 tools/audit-checks/check_user_agent.py --self-test
  python3 tools/audit-checks/test_check_updater_manifest_keys.py
  python3 tools/audit-checks/test_check_comment_paths.py
  python3 tools/audit-checks/test_check_build_secrets.py
  python3 tools/audit-checks/test_check_polish.py
  python3 tools/audit-checks/test_check_capabilities_open_path.py
  ```

  `test_check_polish.py` copies the files the check reads into a
  throw-away folder, confirms the copy is clean, then plants one fault at a
  time (29 of them, at least one per rule) and requires exit 1, the right
  finding, **and** the check's own last line. That last part is because a
  check that crashes part-way exits non-zero and its traceback can contain
  the words a test looks for -- so the test also runs a copy of the check
  that crashes on purpose, and requires that to count as a failure.

  The pull-request workflow runs all of these self-tests in its blocking
  "Audit-check self-tests" step (every `test_*.py` here, plus
  `check_user_agent.py --self-test`). A failing one marks the pull-request
  check as failed: a red X a maintainer must look at. It is not a required
  check, so it does not by itself block a merge.
  Run them by hand when you change a check.
- **Default exit 0, `--strict` exit 1.** CI runs them advisory; local hooks
  can opt into blocking.

## Adding a check

Good candidates are pairs of sources that must agree but have no compiler
link between them. Ideas not yet implemented:

- `engines.toml` engine IDs ↔ the `EngineCommandBuilder` implementations
  registered in `engine_runner.rs`.
- `tool-versions.toml` tool IDs ↔ the tools `dependency_manager.rs` installs.
- Rust `AppSettings` fields ↔ the TypeScript `AppSettings` type (watch for
  serde renames — high false-positive risk; validate carefully before adding).

(The i18n idea that used to be listed here — keys referenced via `t('x')` ↔
keys present in `public/locales/en/translation.json` — is implemented as
`check_i18n.py`, above.)
