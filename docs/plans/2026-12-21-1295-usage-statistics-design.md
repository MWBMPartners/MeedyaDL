# Usage statistics in MeedyaDL — design for approval (#1295)

Drafted 21 Dec 2026 (Opus, High) under D-032, D-046 and D-131. Nothing here is built. The switch stays disabled until the owner approves this. The owner answers only the two questions at the end; everything else is settled from earlier answers and the owner's principles, and each such point says which.

## 1. Purpose

To learn, with the person's permission, how many people use MeedyaDL, on which systems, and how often downloads from each service work or fail. This guides which platforms and services get attention first. It is not for advertising, profiling or tracking anyone.

## 2. Terms used

- **Usage statistics**: the small daily summary described in section 4.
- **Install ID**: a random number MeedyaDL makes for itself (a "UUID", 32 random characters). It says nothing about the person or computer. It only lets support match a person's quoted ID to their reports, and lets reports be deleted on request.
- **Back end**: the part of MeedyaDL written in Rust that runs behind the window. The **page** is the visible window.
- **Our API**: MWBM-IntAppsAPI, MWBM's own server, which already answers the "is a feature paused?" check.
- **Build-time values**: settings baked into an official build from GitHub secrets (the existing `INTAPPS_*` three). A build without them never contacts our API.
- **Remote pause switch**: the existing way to pause a feature from our API without shipping an update.
- **Legal basis**: the reason UK/EU data-protection law accepts for handling data; here, the person's consent.

## 3. Opt-in rules (settled)

1. **Off unless the person says yes** (D-046). Nothing is counted, stored or sent while off: not even locally.
2. **Old stored "on" values reset to off** (owner's principles: a choice made under a switch that did nothing, or on main/beta/release-candidate where the switch wrongly says data is sent, is not consent to this design). Settings schema v18 to v19 sets `analytics_enabled` to false for everyone once.
3. **Asked once** (D-046), like the crash-report question: a "Help Improve MeedyaDL" window with **Yes, send usage statistics** / **No thanks**. Closing it means No. Shown only after setup is finished, never in the same launch as the crash-report question (so new users see it on their second launch), never twice. Answer saved through `set_stored_preference` (new `UsageStatisticsChoice { enabled }`, which also sets a new `usage_stats_prompt_shown`). Changeable any time in Settings > Advanced.
4. **No question and no switch in a build that cannot send** (no build-time values: forks, local builds). The polish rule says nothing may look like it does something it cannot.
5. **The install ID is made at the first "yes"**, not before. It lives in its own file in the app data folder, never in settings, so it is never exported, imported or copied to another machine.

## 4. What is sent (proposed; the owner confirms the list, question 1)

One report per **UTC day** (world clock day, so no time of day is sent) on which at least one download was started. No report on a day with no downloads.

| Field | Example | Why |
|---|---|---|
| install ID | random | support can find a person's reports; deletion on request; count installs without counting people |
| app version | 1.13.0-alpha.102 | which builds are in use, and whether a release made failures rise |
| platform | macos / windows / linux | which systems to test first |
| day | 2026-12-21 | trends over time |
| per service: started / finished / failed | apple-music: 12 / 11 / 1 | which services work and where they break |

Definitions: **started** = the person put an item in the queue or pressed Retry (automatic retries and format fallbacks do not count again); **finished** = it ended as done, including "done with warnings"; **failed** = it ended as failed after every automatic retry. Cancelled items are not counted. A service with all three at zero is left out.

## 5. What is NEVER sent

Links, titles, artists, albums, file names, folder paths, song or album numbers, account names, cookies or keys, error messages, settings, language or country, the computer's name, user name, or any hardware number. No per-download events, no times of day, no sessions (there is no "session" in this design). The report body is built only from the fields above; a test fails if anything else appears.

## 6. How it is sent (settled)

- **From the back end only** (owner's principles: one place to check; the page has no network permission for it). New `services/usage_stats_service.rs`.
- **Same route as the feature check**: same three build-time values, same identifying header (`full_user_agent()`, "Group D" of the User-Agent policy, which is used for our API only). Missing values = completely inert, as today.
- **When**: at start-up and every 6 hours, any finished days not yet sent go in one request. Today's counts are saved to the file as they change, so a crash loses nothing.
- **Offline**: unsent days wait in the file, at most 30 days; older ones are dropped.
- **Switching off**: the waiting days are deleted at once and nothing more is sent. The install ID is kept (shown in About) so the person can still ask for deletion.
- **Reset**: About shows the ID with a **Reset** button. Reset asks our API to delete every report under the old ID (retried until it succeeds, the only request ever sent after switching off), then makes a new ID.
- **Remote pause**: a new feature key `core-usage-stats`. While paused nothing is sent; waiting days are kept, still capped at 30. It is not on the list of features that cannot be paused.
- **Silent failure**: like the feature check, a failed send never shows a message or toast; one line in the detailed log only. Statistics can never slow, block or fail a download (counting is an in-memory add; the file write and sending run in the background).

## 7. What to ask of our API (server side)

**Checked 21 Dec 2026: no usage-statistics endpoint exists** on MWBM-IntAppsAPI `main`, `alpha` or `feat/feature-targeting-consolidated`. There is a `tblFeatureAnalytics` table, but it only counts feature checks per app per day, with no install ID: not usable for this. Whether the API is deployed and reachable is **UNVERIFIED** (an earlier note found its documented hostname had no DNS record). The API work comes first; MeedyaDL's switch stays disabled until it is live.

Asks, in order:
1. A receiving endpoint (proposed: POST `/v1/usage/meedyadl`) that accepts a batch of daily reports, checks field shapes strictly and rejects unknown fields.
2. **IP address and User-Agent not stored** for this endpoint. Important: the API's general request log (`tblActivityLog`) stores `request_ip`, `user_agent` and request parameters for every app request today, so this endpoint must be left out of that log (or logged with those blanked and no parameters). Rate limiting by IP may keep an IP only for its short time window.
3. Web-host access logs: how long the hosting company keeps IP addresses is **UNVERIFIED**; find out and state it in the privacy wording.
4. Delete each per-install report after the agreed retention (question 2), by a daily job.
5. Delete-by-install-ID endpoint, used by Reset and by support requests.
6. Consent as the legal basis; an admin view showing only totals; access limited to named staff; deletions and admin access recorded in the audit log.

## 8. Legal notes (not legal advice)

The install ID makes the reports "pseudonymous" personal data under UK and EU GDPR, so the law applies even though no name is sent; that is why the switch must not be called "anonymous". Consent is the legal basis, and UK PECR / EU ePrivacy rules also require consent before storing an ID on someone's device for a non-essential purpose: the opt-in covers both. No special-category data (health, beliefs and the like) is involved. Withdrawing consent must be as easy as giving it (one switch). The privacy wording must name MWBM Partners Ltd as responsible, the purpose, the retention, the right to deletion and how to ask. The owner may wish an adviser to read the final wording.

## 9. Words the person sees (drafts; follow the help rule: no hostnames, endpoints, header or file names)

- **Switch** (Settings > Advanced > Error Reporting): "Send usage statistics" — "Once a day, sends how many downloads were started, finished and failed for each service, with the app version, your system type (Mac, Windows or Linux) and a random ID shown in About. Never links, titles, file names or anything about you. Off unless you turn it on."
- **Question window**: "Help improve MeedyaDL? MeedyaDL can send a short daily count of how many downloads worked or failed, and on which system. No links, titles or personal details are ever included. You can change this any time in Settings."
- **About**: "Usage statistics ID: …  [Reset]" — "Quote this if you contact support. Reset deletes the statistics already sent and starts a new ID."
- **TERMS.md section 5**, new bullet: "**Usage statistics**: off unless you switch it on. Once a day it sends counts of downloads started, finished and failed per service, the app version, your system type and a random ID made by the app. Your internet address is not stored. Reports are deleted after [retention]; you can delete them sooner with Reset in About." Also README privacy lines, `help/settings.md`, `help/troubleshooting.md` (next to crash reporting), `help/faq.md`, `help/about.md`.

## 10. Tests

Off: no counting, no file, no request (fake transport records zero calls). Migration v18 to v19 turns every stored true to false and keeps other fields. Report body: exact field set, golden JSON; a test fails on any extra field. Counting: started/finished/failed per definition, retries and fallbacks not double-counted, cancel not counted, a refused state change not counted. Days: UTC rollover, no partial day sent, no report for an empty day, 30-day cap. Opt-out deletes waiting days. Reset sends one deletion then a new ID, retried when offline. Paused flag stops sending and keeps days. Missing build-time values: inert, no question, no switch. Import/export never carries the ID or the choice. Question shown once, never with the crash question. Frontend: modal and About tests; `check_polish.py` entry for the old switch removed.

## 11. Build steps for later (Sonnet, Medium; after approval and after the API endpoint is live)

1. Settings v18 to v19 (reset; add `usage_stats_prompt_shown`), Rust and TypeScript types.
2. `usage_stats_service.rs`: ID file, day counters, waiting days, sender, Reset, pause key; hooks where `set_error`/`set_complete` report a real change and at enqueue/Retry.
3. `StoredPreference::UsageStatisticsChoice`; IPC for ID read and Reset.
4. Page: question modal (reuse the crash modal pattern), live switch, About line; remove the `EMPTY_HANDLER_ALLOWED` entry.
5. Docs in section 9, decision record, changelog trailer.
6. **Release wiring**: nothing new. The three `INTAPPS_*` values are already supplied in all three `env:` blocks of `release.yml` (checked), and the page needs none. If any new build-time value is added later it goes into all three blocks in the same change, as `check_build_secrets.py` enforces.

## Questions for the owner (only these two)

1. **The event list.** Recommended: exactly section 4 (install ID, app version, platform, day, per-service started/finished/failed). Reason: answers "who uses what, and does it work" with the least data. Not recommended unless wanted: processor type (Intel/ARM; useful only for the experimental Linux ARM builds), update channel, or a report on days with no downloads (would count idle installs but adds a report every day).
2. **Retention.** Recommended: per-install reports deleted after **13 months**; whole-app totals with no install ID may be kept indefinitely, as they identify nobody. Reason: 13 months allows a same-month-last-year comparison with a month's margin, and nothing longer is needed for the purpose.

---

## Owner's answers (21 December 2026, recorded as D-137)

- **Event list:** the recommended list plus the extras (processor type and update channel), but **no reports on idle days** (a report is sent only on days with downloads).
- **Retention:** per-install reports deleted after 13 months; whole-app totals with no install ID kept for ever.
- Nothing is built until the statistics address exists on the server side (outside this repository). The switch stays disabled meanwhile.
