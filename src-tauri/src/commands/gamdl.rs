// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// GAMDL download execution IPC commands.
// Handles starting downloads, cancelling active downloads, retrying
// failed downloads, clearing completed items, and querying the download
// queue status. Downloads are managed by the download_queue service
// which handles concurrent execution, fallback quality, and retries.
//
// ## Architecture
//
// These are Tauri IPC command handlers — the bridge between the React/TypeScript
// frontend and the Rust backend. Each `#[tauri::command]` function is callable
// from the frontend via `invoke()` in `src/lib/tauri-commands.ts`.
//
// The download lifecycle is:
//   1. Frontend calls `startDownload(request)` -> `start_download()`
//   2. Download is enqueued in the `QueueHandle` (a Tokio Mutex-wrapped queue)
//   3. `process_queue()` picks up the item and spawns a GAMDL subprocess
//   4. Frontend polls `getQueueStatus()` -> `get_queue_status()` for progress
//   5. Frontend can cancel via `cancelDownload(id)` -> `cancel_download()`
//
// ## Frontend Mapping (src/lib/tauri-commands.ts)
//
// | Rust Command          | TypeScript Function        | Line |
// |-----------------------|----------------------------|------|
// | start_download        | startDownload()            | ~99  |
// | cancel_download       | cancelDownload()           | ~104 |
// | retry_download        | retryDownload()            | ~109 |
// | clear_queue           | clearQueue()               | ~114 |
// | get_queue_status      | getQueueStatus()           | ~119 |
// | check_gamdl_update    | checkGamdlUpdate()         | ~124 |
// | export_activity_log   | exportActivityLog(entries)  |      |
//
// ## References
//
// - Tauri IPC commands: https://v2.tauri.app/develop/calling-rust/
// - Tauri State management: https://v2.tauri.app/develop/state-management/
// - Tauri Events (emit): https://v2.tauri.app/develop/calling-frontend/

// serde::Serialize is required for any struct returned to the frontend — Tauri
// serializes return values to JSON before sending them over the IPC bridge.
use serde::Serialize;
// AppHandle provides access to Tauri's managed state and app-level APIs.
// Emitter allows sending events from Rust to the frontend (e.g., "download-queued").
// State<'_, T> is Tauri's dependency injection for managed state (see main.rs setup).
use tauri::{AppHandle, Emitter, State};

// DownloadRequest: the deserialized JSON payload from the frontend containing
// URLs and optional per-download quality/format overrides.
// QueueItemStatus: per-item status info (id, state, progress, error message).
use crate::models::download::{DownloadRequest, QueueItemStatus, StartDownloadResult};
// download_queue module contains the queue processing logic (process_queue).
// QueueHandle is an Arc<Mutex<DownloadQueue>> shared across all command invocations.
use crate::services::download_queue::{self, QueueHandle};
use crate::utils::activity_log::{emit_app_log, emit_verbose_app_log};

/// Status of all items in the download queue.
///
/// This struct is serialized to JSON and returned to the frontend by
/// `get_queue_status()`. The frontend uses it to render the download queue
/// UI panel with progress bars, status badges, and action buttons.
///
/// Implements `Serialize` (required by Tauri for IPC return values).
/// See: <https://v2.tauri.app/develop/calling-rust/#return-types>
#[derive(Debug, Clone, Serialize)]
pub struct QueueStatus {
    /// Total number of items in the queue (all states combined)
    pub total: usize,
    /// Number of items currently downloading (state == Active)
    pub active: usize,
    /// Number of items waiting to start (state == Queued)
    pub queued: usize,
    /// Number of items that completed successfully (state == Completed)
    pub completed: usize,
    /// Number of items that failed with errors (state == Failed)
    pub failed: usize,
    /// Detailed status for each queue item, including per-item progress,
    /// error messages, and the original download request parameters.
    pub items: Vec<QueueItemStatus>,
}

/// Resolves which media service an **already-queued** item belongs to, for
/// the enqueue-seam feature-availability gate on the retry paths.
///
/// Three-step resolution:
///   1. the item's own `service` field (the kebab-case platform id written
///      at enqueue time by the multi-service queue);
///   2. failing that, URL sniffing via `MediaServiceId::from_url` — covers
///      items persisted by a build older than multi-service support, where
///      `service` is `None`;
///   3. failing that, Apple Music — the only service that has ever been
///      dispatchable, so an unlabelled legacy item is Apple Music by
///      construction.
///
/// Never returns `None`: a gate that couldn't identify the service would
/// have to choose between refusing everything (breaks retries on a
/// malformed item) or allowing everything (a silent hole in the gate).
/// Falling back to the only implemented service avoids both.
fn service_for_queue_item(item: &QueueItemStatus) -> crate::models::media_service::MediaServiceId {
    use crate::models::media_service::MediaServiceId;

    item.service
        .as_deref()
        .and_then(|id| match id {
            "apple-music" => Some(MediaServiceId::AppleMusic),
            "youtube-music" => Some(MediaServiceId::YouTubeMusic),
            "youtube" => Some(MediaServiceId::YouTube),
            "spotify" => Some(MediaServiceId::Spotify),
            "bbc-iplayer" => Some(MediaServiceId::BBCiPlayer),
            _ => None,
        })
        .or_else(|| {
            item.urls
                .iter()
                .find_map(|url| MediaServiceId::from_url(url))
        })
        .unwrap_or(MediaServiceId::AppleMusic)
}

/// Domains allowlisted for `http`/`https` URLs submitted to `start_download`.
///
/// Reject any URL whose host does not exactly match an Apple Music, Apple
/// Music Classical, legacy iTunes, or Spotify domain (#459 / M9-5). Matching
/// is done via `url::Url::host_str()` (not substring search), so tricks like
/// `evil.com/?next=music.apple.com/...` cannot bypass the check.
const SUPPORTED_HOSTS: &[&str] = &[
    "music.apple.com",
    "classical.apple.com",
    "itunes.apple.com",
    // Spotify (M9-5): host allowlist accepts Spotify URLs, but the M9
    // anti-ban dispatch gate (evaluated in `start_download` immediately
    // after this classification) enforces dev-access + consent +
    // daily-cap before the URL is allowed to reach the queue.
    "open.spotify.com",
];

/// Names a service we recognise but cannot download from yet.
///
/// Used only to word the refusal well (#1157). A link to one of these is a
/// perfectly good link — MeedyaDL just has no engine wired up for it. Saying
/// "unsupported URL" of such a link reads as "you got this wrong", which sends
/// people off re-checking something that was never the problem.
///
/// Kept deliberately separate from [`SUPPORTED_HOSTS`]: that list decides what
/// is allowed through, and must not grow by accident. This one only decides
/// what to call something already refused, so a wrong entry here can change a
/// sentence but can never let a download start.
///
/// Mirrors `SERVICE_DOMAINS` in `src/lib/url-parser.ts`. When a service moves
/// from "planned" to "works", it leaves this list and joins the one above.
///
/// # Arguments
///
/// * `host` -- The lower-cased host from the link.
///
/// # Returns
///
/// The service's name as a person would write it, or `None` when the host is
/// not one we recognise at all.
fn recognised_but_unsupported_service(host: &str) -> Option<&'static str> {
    // Hosts MeedyaDL recognises but cannot download from yet: (domain, name a
    // person would write). Matching is by whole domain or sub-domain only. A
    // longer domain is listed before any shorter domain it ends with
    // (music.youtube.com before youtube.com), so the first match is the most
    // specific and music.youtube.com is not reported as YouTube.
    const RECOGNISED: &[(&str, &str)] = &[
        ("music.youtube.com", "YouTube Music"),
        ("youtube.com", "YouTube"),
        ("youtu.be", "YouTube"),
        ("bbc.co.uk", "BBC iPlayer"),
        ("bbc.com", "BBC iPlayer"),
    ];
    RECOGNISED
        .iter()
        .find(|(domain, _)| host == *domain || host.ends_with(&format!(".{domain}")))
        .map(|(_, name)| *name)
}

/// Validates and classifies a batch of submitted URLs by media service.
///
/// This is the **sole classification seam** for `start_download`'s two
/// enqueue-time gates: the remote feature-availability gate
/// (`feature_flag_service::service_gate`) and the M9 Spotify anti-ban
/// dispatch gate (`spotify_anti_ban::evaluate_dispatch_gate`). Both gates
/// key off the `has_spotify` / `has_apple_music` flags returned here, so
/// any URL shape that should be treated as belonging to a gated service
/// MUST be recognised in this function — a shape that slips through
/// unclassified silently bypasses both gates for that URL.
///
/// ## Recognised shapes
///
/// * `http(s)://<allowlisted host>` — the standard case. Rejected with
///   `Err` if the scheme is http(s) but the host isn't on
///   [`SUPPORTED_HOSTS`].
/// * `spotify:...` — bare Spotify URIs (e.g. `spotify:album:1234`), which
///   the frontend already treats as equivalent to an `open.spotify.com`
///   link (see `DownloadForm.tsx`'s `hasSpotify` check). These carry no
///   `host_str()` (non-hierarchical/opaque URI per RFC 3986), so they can
///   never match [`SUPPORTED_HOSTS`] and are classified via
///   `Url::scheme()` instead. Prior to this function's introduction, this
///   shape fell through the classification `if` with **no branch at
///   all**: no host check (there is none to fail), no `has_spotify` flip,
///   and silent pass-through — the URI reached the queue having evaded
///   both gates entirely.
/// * Anything else that fails to parse as a URL at all (`url::Url::parse`
///   error) is rejected with `Err`, unchanged from prior behaviour.
/// * Any other scheme that parses successfully (e.g. `ftp://host`,
///   `mailto:x@y`) is intentionally left unclassified and unrejected —
///   this is pre-existing behaviour this function preserves rather than
///   widens. Such URLs still fail later, at the per-engine subprocess
///   command builder's `http(s)://`-prefix check (see
///   `reject_bare_spotify_uris` doc comment for why `spotify:` gets an
///   explicit, earlier, clearer rejection instead of relying on that
///   generic downstream failure).
///
/// # Returns
/// `Ok((has_spotify, has_apple_music))` on success, or `Err` with a
/// user-facing message for an unparseable URL or a disallowed http(s)
/// host.
fn classify_batch_urls(urls: &[String]) -> Result<(bool, bool), String> {
    // Whether any URL in the batch is a Spotify URL — drives the
    // feature-availability gate and the M9 anti-ban dispatch gate.
    let mut has_spotify = false;
    // Whether any URL in the batch targets Apple Music (incl. Classical and
    // legacy iTunes hosts) — drives the feature-availability gate.
    let mut has_apple_music = false;

    for url in urls {
        let parsed = url::Url::parse(url).map_err(|e| format!("Invalid URL '{url}': {e}"))?;
        if parsed.scheme() == "http" || parsed.scheme() == "https" {
            let host = parsed.host_str().unwrap_or("").to_lowercase();
            // Check for an exact host match or a subdomain (e.g., "geo.music.apple.com").
            // Use strip_suffix to avoid per-iteration string allocations.
            let is_supported = SUPPORTED_HOSTS.iter().any(|&allowed| {
                host == allowed
                    || host
                        .strip_suffix(allowed)
                        .is_some_and(|prefix| prefix.ends_with('.'))
            });
            if !is_supported {
                // Say WHICH kind of "no" this is (#1157).
                //
                // A link to YouTube or BBC iPlayer is not a mistake the person
                // made — it is a good link to a service MeedyaDL cannot
                // download from yet. Telling them it is unsupported invites
                // them to check a link that was fine all along, and this
                // project has form here: Apple Music Classical links were
                // rejected for a long time while being exactly the kind of
                // link MeedyaDL was meant to accept.
                //
                // The frontend says the same thing, but that only helps people
                // who came through the form. Deep links, the clipboard watcher,
                // dragging a link onto the window and importing a queue file
                // all arrive here without passing through it, so the message
                // has to be right in both places.
                return Err(match recognised_but_unsupported_service(&host) {
                    Some(service) => format!(
                        "MeedyaDL cannot download from {service} yet. The link itself is fine — support for that service is planned. ({url})"
                    ),
                    None => format!(
                        "That does not look like a link MeedyaDL recognises: {url}. It supports Apple Music, Apple Music Classical and iTunes links."
                    ),
                });
            }
            if host.ends_with("open.spotify.com") {
                has_spotify = true;
            } else {
                // Every other allowed host is an Apple Music family host
                // (music / classical / itunes, plus subdomains such as
                // geo.music.apple.com) — the allowlist above guarantees it.
                has_apple_music = true;
            }
        } else if parsed.scheme() == "spotify" {
            has_spotify = true;
        }
    }

    Ok((has_spotify, has_apple_music))
}

/// Rejects bare `spotify:` URIs with a clear, actionable error.
///
/// `classify_batch_urls` recognises `spotify:...` URIs so they are
/// correctly subject to the feature-availability gate and the M9 anti-ban
/// dispatch gate in `start_download` — that's the security-relevant fix
/// for the classification gap. But passing those gates doesn't mean the
/// URI is actually downloadable today: `MediaServiceId::from_url()` (used
/// by `DownloadQueue::enqueue()` to pick an engine) only recognises
/// `open.spotify.com` links, and both
/// `gamdl_service::build_gamdl_command_public()` and
/// `spotify_service::build_votify_command()` reject any URL that doesn't
/// start with `http://`/`https://` right before the subprocess is
/// spawned. Left unguarded, a `spotify:` URI that cleared the gates above
/// would be enqueued with `service: None`, treated as a legacy Apple
/// Music item by `process_queue()`'s `item_service.is_none()` fallback,
/// dispatched to GAMDL, and fail with GAMDL's generic "Invalid URL (must
/// start with http:// or https://)" — a message that never mentions
/// Spotify and would send the user down the wrong debugging path.
///
/// Called in `start_download` **after** both gates, so a paused/blocked
/// Spotify batch still surfaces the gate's message (dev-access, consent,
/// daily cap, or the feature-availability notice) rather than this one —
/// this is a routability check for the shape of the URL, not a second
/// classification/gating pass.
fn reject_bare_spotify_uris(urls: &[String]) -> Result<(), String> {
    for url in urls {
        if url.starts_with("spotify:") {
            return Err(format!(
                "Spotify URIs in the 'spotify:...' form aren't downloadable directly yet — copy the open.spotify.com link instead: {url}"
            ));
        }
    }
    Ok(())
}

/// Starts a new download by adding it to the queue.
///
/// **Frontend caller:** `startDownload(request)` in `src/lib/tauri-commands.ts`
///
/// The download request includes the Apple Music URL(s) and optional
/// quality/format overrides. If no overrides are specified, the global
/// settings are used. The download is added to the queue and will be
/// processed when a slot becomes available (default: 1 concurrent).
///
/// Returns a unique download ID (UUID) for tracking progress and cancellation.
///
/// # Arguments
/// * `app` - Tauri `AppHandle`, injected automatically by the IPC runtime.
///   Used to access managed state, emit events, and resolve paths.
/// * `queue` - The download queue state, injected via `State<'_, QueueHandle>`.
///   This is a Tokio Mutex-wrapped `DownloadQueue` registered in `main.rs`.
///   See: <https://v2.tauri.app/develop/state-management>/
/// * `request` - The download request payload deserialized from the frontend JSON.
///   Contains `urls: Vec<String>` and optional override fields.
/// * `skip_auto_start` - When `Some(true)`, the item is queued but `process_queue()`
///   is NOT called, regardless of the `auto_start_queue` setting. Used by the
///   frontend when the device is offline — the item sits in `Queued` state until
///   the user manually starts the queue or a future online download triggers processing.
///
/// # Returns
/// * `Ok(StartDownloadResult)` - Contains the download ID (UUID v4) and an optional
///   `duplicate_warning` message when the URL is already in the active queue.
/// * `Err(String)` - Human-readable error message if the event emission fails.
///
/// # Errors
/// Returns an error if emitting the `"download-queued"` event to the frontend fails.
///
/// # Events Emitted
/// * `"download-queued"` - Emitted with the download ID after successful enqueue.
///   The frontend listens for this to update the queue UI immediately.
///   See: <https://v2.tauri.app/develop/calling-frontend>/
#[tauri::command]
pub async fn start_download(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    request: DownloadRequest,
    skip_auto_start: Option<bool>,
) -> Result<StartDownloadResult, String> {
    // Rate limit: max 10 downloads per minute
    crate::utils::rate_limiter::check_rate_limit("start_download", 10, 60)?;

    // Load current settings for merging with per-download overrides.
    // If settings can't be loaded (corrupted file, etc.), fall back to defaults
    // so the download can still proceed with sensible quality/format choices.
    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();

    // Verbose: log key settings for debugging
    emit_verbose_app_log(
        &app,
        &format!(
            "Download settings: codec={:?}, wrapper={}, cookies={}, output={}",
            settings.default_song_codec,
            settings.use_wrapper,
            settings.cookies_path.as_deref().unwrap_or("(none)"),
            settings.output_path,
        ),
    );

    // Normalize non-geographic Apple Music URLs by injecting a storefront
    // code. GAMDL requires a 2-letter storefront in the URL path (e.g., /us/).
    // MeedyaDL detects URLs missing a storefront and injects one based on the
    // OS locale (or "us" as fallback). The storefront is cosmetic for GAMDL
    // (it uses the user's cookies/wrapper auth to determine the real storefront)
    // but structurally required for GAMDL's URL regex to match.
    let mut request = request;

    // Validate all URLs belong to supported domains (#459) and classify
    // the batch by service. See `classify_batch_urls` doc comment for the
    // full rationale (host allowlist + bare `spotify:` URI handling).
    let (has_spotify, has_apple_music) = classify_batch_urls(&request.urls)?;

    // ---------------------------------------------------------------
    // Remote feature-availability gate (enqueue seam).
    // ---------------------------------------------------------------
    //
    // Placement is load-bearing: this runs immediately after host
    // classification and BEFORE every mutation in this function — before
    // `history_service::remove_entries_for_urls`, before the batch / artist
    // duplicate planners, and before any `q.enqueue(...)`. A paused service
    // must leave the queue and the history file exactly as it found them.
    //
    // This is the AUTHORITATIVE check. `DownloadForm.tsx` has a courtesy
    // check that fires first for the common path, but deep links, the
    // clipboard monitor, drag-and-drop and manifest import all reach this
    // command without ever passing through that form.
    //
    // Resolution is synchronous and never touches the network (see
    // `feature_flag_service::service_gate`), so an offline user pays nothing
    // for it. Unknown keys fail open.
    //
    // Mirrors the shape of the M9 Spotify dispatch gate immediately below:
    // evaluate the whole batch first, then refuse to queue ANY of it if a
    // service is paused — a partially-blocked batch fails fast with a
    // service-specific message instead of silently dropping half the URLs.
    {
        use crate::models::media_service::MediaServiceId;
        use crate::services::feature_flag_service::service_gate;

        let mut batch_services: Vec<MediaServiceId> = Vec::new();
        if has_apple_music {
            batch_services.push(MediaServiceId::AppleMusic);
        }
        if has_spotify {
            batch_services.push(MediaServiceId::Spotify);
        }

        for service in &batch_services {
            if let Err(message) = service_gate(&app, service) {
                // Exactly one activity-log line per refusal, naming only the
                // service. The server-authored notice text goes back to the
                // caller as the Err payload (which the frontend surfaces as
                // a toast); it is deliberately NOT duplicated into the log.
                emit_app_log(
                    &app,
                    &format!(
                        "Download refused — {} downloads are paused by a service notice",
                        service.display_name()
                    ),
                );
                log::info!(
                    "start_download refused: {} is disabled by feature availability",
                    service.display_name()
                );
                return Err(message);
            }
        }
    }

    // M9-5 dispatch gate. When the batch contains any Spotify URL,
    // we evaluate the four-outcome gate before any queue mutation
    // happens. This means a partially-blocked batch (e.g. user
    // pasted an Apple Music URL and a Spotify URL together while
    // consent isn't acknowledged) fails fast with a Spotify-specific
    // error rather than enqueuing the Apple side and silently
    // dropping the Spotify side. The gate evaluation lives in
    // commands::spotify_anti_ban::evaluate_dispatch_gate so the IPC
    // preview and the dispatch enforcement share the exact same
    // four-outcome logic — see #101 (M9-4).
    if has_spotify {
        use crate::commands::spotify_anti_ban::{evaluate_dispatch_gate, DispatchGateOutcome};
        let counter = crate::services::spotify_anti_ban::load_counter(&app);
        match evaluate_dispatch_gate(&settings, &counter) {
            DispatchGateOutcome::Allowed => {
                // Proceed — the gate is permissive. The actual votify
                // subprocess dispatch is wired in subsequent M9-* PRs
                // (queue-level routing); the IPC layer's job is to
                // refuse-to-queue when the gate says block.
                log::info!("Spotify dispatch gate: Allowed");
            }
            DispatchGateOutcome::DevAccessRequired => {
                // Spotify is a developer-only preview: answered like any
                // other service MeedyaDL cannot download from yet, never with
                // a pointer to the hidden switch (see SPOTIFY_NOT_AVAILABLE).
                return Err(crate::services::spotify_anti_ban::SPOTIFY_NOT_AVAILABLE.to_string());
            }
            DispatchGateOutcome::ConsentRequired => {
                return Err("Spotify downloads require first-run consent. \
                     Open the Spotify settings panel and accept the \
                     account-ban-risk acknowledgment before queueing."
                    .to_string());
            }
            DispatchGateOutcome::MissingSpotifyDll => {
                return Err("Spotify desktop session needs the Spotify Windows \
                     desktop DLL (Spotify v1.2.88.483 — 'Spotify.exe' / \
                     'spotify.dll'). Set the path under Settings > \
                     Services > Spotify > Session, or switch session_type \
                     to 'librespot' / 'web'."
                    .to_string());
            }
            DispatchGateOutcome::MissingWvd => {
                return Err("Spotify web session needs a Widevine '.wvd' file. \
                     Set the path under Settings > Services > Spotify > \
                     Session, or switch session_type to 'librespot' / \
                     'desktop'. (Widevine files are user-supplied; see \
                     the help page for acquisition guidance.)"
                    .to_string());
            }
            DispatchGateOutcome::DailyCapReached { count, cap } => {
                return Err(format!(
                    "Spotify daily download cap reached ({count} / {cap}). \
                     The counter resets at local midnight. To raise the cap, \
                     edit Settings > Services > Spotify > Anti-ban."
                ));
            }
        }
    }

    // Bare `spotify:` URI routability guard — see `reject_bare_spotify_uris`
    // doc comment. Runs after both gates above so a paused/blocked batch
    // still gets the gate's message, not this one.
    reject_bare_spotify_uris(&request.urls)?;

    let original_urls = request.urls.clone();
    request.urls = request
        .urls
        .into_iter()
        .map(|url| crate::services::apple_music_api::normalize_apple_music_url(&url))
        .collect();

    // Log when normalization occurs so the user sees what happened.
    // Two distinct rewrites can fire inside `normalize_apple_music_url`:
    //   - iTunes-host rewrite (#568): `itunes.apple.com` → `music.apple.com`
    //     plus stripping the legacy `id` prefix from numeric IDs.
    //   - Storefront injection: missing `/<storefront>/` segment filled in
    //     from the OS locale (or `us` as a last-resort default).
    // Both can apply to the same URL (e.g. a non-geographic iTunes URL
    // gets host-rewritten AND storefront-injected). Detect each
    // contribution by host comparison so the user-facing log line is
    // accurate, not just the generic "storefront auto-detected" we used
    // to emit for every change.
    for (original, normalized) in original_urls.iter().zip(request.urls.iter()) {
        if original != normalized {
            let was_itunes_rewrite =
                original.contains("itunes.apple.com") && !normalized.contains("itunes.apple.com");
            let message = if was_itunes_rewrite {
                format!(
                    "Legacy iTunes URL rewritten to music.apple.com (GAMDL doesn't accept itunes.apple.com): {normalized}"
                )
            } else {
                format!("URL normalized — storefront auto-detected: {normalized}")
            };
            log::info!("Normalized URL: {original} → {normalized}");
            emit_app_log(&app, &message);
        }
    }

    // URL audit diagnostics (#546/#547/#548/#549 — part of the #487
    // umbrella). Classify each URL and emit one log line per matching
    // class so downstream filename-path behaviour can be correlated with
    // the URL class without replaying the download. Per-URL (not batched)
    // so each offending URL lands as its own activity-log entry in
    // timestamp order. All four classes are orthogonal except library,
    // which is skipped by the #549 catch-all (library URLs already have
    // their own #546 trace).
    //
    // - #546: `/library/` URLs pass through to GAMDL unchanged; no
    //   MeedyaDL storefront injection, prefetch, or Tier 4 safety net.
    // - #547: `classical.apple.com` URLs ride the same templates as
    //   `music.apple.com` — movement-title collisions are the risk.
    // - #548: `itunes.apple.com` URLs parse cleanly after the regex gap
    //   fix, but GAMDL's own URL regex compatibility is unverified — WARN.
    // - #549: host-allowed URLs that fail `parse_apple_music_url` after
    //   normalisation (uploaded / post videos and any novel path) — WARN.
    for url in &request.urls {
        let is_library = url.contains("/library/");

        if is_library {
            log::info!("Library URL passed through to GAMDL (#546): {url}");
            // GAMDL v3.7 (#870) extended library URL support to songs +
            // music-videos + i.* ID prefix (in addition to the existing
            // playlists/albums + p./l. prefixes). MeedyaDL recognises all
            // /library/ URLs via substring match in the frontend URL parser
            // and passes them through to GAMDL untouched. Catalog metadata
            // enrichment is skipped for library items to avoid noisy 404s
            // when downloading personal uploads (#871).
            emit_app_log(
                &app,
                &format!(
                    "Library URL detected (#546) — passed through to GAMDL unchanged; catalog enrichment skipped (#871 / GAMDL v3.7+ supports /library/{{albums,playlists,songs,music-videos}}/{{p,l,i}}.*): {url}"
                ),
            );
        }

        if url.contains("itunes.apple.com") {
            // #568 added an iTunes-host rewrite to `normalize_apple_music_url`
            // that runs BEFORE this audit pass — recognised iTunes URL
            // shapes (album / song / music-video / artist / playlist) get
            // rewritten to music.apple.com. So if we still see an
            // itunes.apple.com URL here, it didn't match any of those
            // shapes (e.g. a `/lookup`-style URL or a novel path the
            // rewrite alternation doesn't cover yet). GAMDL will reject
            // it; warn the user so they can convert manually.
            log::warn!(
                "iTunes URL didn't match the rewrite alternation (#568 / #548) — GAMDL will reject: {url}"
            );
            emit_app_log(
                &app,
                &format!(
                    "iTunes URL detected but couldn't be auto-rewritten — please copy the music.apple.com link instead: {url}"
                ),
            );
        }

        if url.contains("classical.apple.com") {
            log::info!("Classical URL routed through shared Apple Music pipeline (#547): {url}");
            emit_app_log(
                &app,
                &format!(
                    "Classical URL detected (#547) — same templates as music.apple.com; watch for movement-title collisions: {url}"
                ),
            );
        }

        if !is_library && crate::services::apple_music_api::parse_apple_music_url(url).is_none() {
            // Two known shapes land here:
            //   1. Uploaded videos (`downloader_uploaded_video.py` route in
            //      GAMDL — label/artist-uploaded backstage clips, live
            //      sessions, interviews). URL pattern is undocumented but
            //      GAMDL has full handling. Decision per #549: accept the
            //      URL, let GAMDL handle it, but warn the user that the
            //      MeedyaDL prefetch + Tier 4 MV safety net don't apply.
            //      Wiring for proper MV-safe routing is deferred to a
            //      follow-up once a concrete test URL is available.
            //   2. Genuinely novel paths (Apple may add new shapes).
            //
            // We can't tell the two apart from the URL alone, so the
            // message names uploaded videos as the most common case and
            // leaves the door open for others.
            log::warn!(
                "Unrecognised Apple Music URL shape (#549) — passed to GAMDL without MeedyaDL prefetch or safety net: {url}"
            );
            emit_app_log(
                &app,
                &format!(
                    "Unrecognised Apple Music URL (#549) — likely an uploaded-video, post, or novel path. GAMDL will try to handle it but MeedyaDL's metadata prefetch and music-video filename safety net don't apply; same-title collisions are possible: {url}"
                ),
            );
        }
    }

    // Check for duplicate URLs already in the active queue. This is a
    // non-blocking warning — the download proceeds regardless, but the
    // frontend can show a toast to let the user know.
    let duplicate_warning = {
        let q = queue.lock().await;
        if q.has_duplicate_urls(&request.urls) {
            log::info!(
                "Duplicate URL detected in queue: {}",
                request.urls.join(", ")
            );
            Some("This URL is already in the queue".to_string())
        } else {
            None
        }
    };

    // Batch cross-URL dedup (#513). When the user pastes multiple URLs
    // in one request (e.g. an album + a playlist that overlap), walk
    // every album/playlist URL's track list and apply a source-priority
    // filter (song > album > playlist) so any given track is claimed by
    // exactly one URL. URLs that end up winning nothing are dropped from
    // the request; URLs that partially win are rewritten to per-track
    // URLs. Song/artist/video URLs pass through unchanged.
    //
    // Runs BEFORE the single-URL album and playlist planners (#512 /
    // #514) so the later planners see the already-trimmed URL list.
    if !matches!(
        settings.duplicate_detection.scope,
        crate::models::settings::DuplicateDetectionScope::Off
    ) && request.urls.len() > 1
    {
        let queued_keys = {
            let snapshot = {
                let q = queue.lock().await;
                q.get_status()
            };
            crate::services::duplicate_detector::collect_queued_keys(
                &snapshot,
                settings.duplicate_detection.scope,
                settings.duplicate_detection.key_strategy,
            )
        };
        let history_keys =
            crate::services::duplicate_detector::collect_history_keys_with_db_augment(
                &settings.output_path,
                settings.duplicate_detection.scope,
                settings.duplicate_detection.key_strategy,
                &app,
            );
        if let Some(batch_plan) = crate::services::duplicate_detector::plan_batch_deduplication(
            &app,
            &request.urls,
            &settings,
            &queued_keys,
            &history_keys,
        )
        .await
        {
            for line in &batch_plan.activity_lines {
                emit_app_log(&app, line);
            }
            if batch_plan.skipped_count > 0 || batch_plan.dropped_url_count > 0 {
                emit_app_log(
                    &app,
                    &format!(
                        "Batch dedup: {} track(s) skipped, {} URL(s) dropped",
                        batch_plan.skipped_count, batch_plan.dropped_url_count
                    ),
                );
            }

            // Apply the per-URL actions, preserving original paste order.
            let mut new_urls: Vec<String> = Vec::with_capacity(request.urls.len());
            for (i, action) in batch_plan.per_url.iter().enumerate() {
                match action {
                    crate::services::duplicate_detector::BatchUrlAction::KeepOriginal => {
                        if let Some(u) = request.urls.get(i) {
                            new_urls.push(u.clone());
                        }
                    }
                    crate::services::duplicate_detector::BatchUrlAction::Replace(urls) => {
                        new_urls.extend(urls.iter().cloned());
                    }
                    crate::services::duplicate_detector::BatchUrlAction::Drop => {
                        // Skip entirely.
                    }
                }
            }

            if new_urls.is_empty() {
                emit_app_log(
                    &app,
                    "Nothing queued — every track across the batch is already downloaded or queued",
                );
                return Ok(StartDownloadResult {
                    download_id: String::new(),
                    duplicate_warning: Some(
                        "Every track in this batch is already downloaded or queued".to_string(),
                    ),
                });
            }
            request.urls_rewritten |= batch_plan.per_url.iter().any(|a| {
                matches!(
                    a,
                    crate::services::duplicate_detector::BatchUrlAction::Replace(_)
                )
            });
            request.urls = new_urls;
        }
    }

    // Multi-select artist auto-select: if the URL is an artist URL and
    // multiple modes are configured, split into N separate downloads (one
    // per mode). GAMDL only accepts a single --artist-auto-select value,
    // so MeedyaDL creates separate queue items for each selected mode.
    let is_artist_url = request.urls.iter().any(|u| u.contains("/artist/"));
    let artist_modes = &settings.artist_auto_select_multi;

    if is_artist_url && artist_modes.len() > 1 {
        // Capture URL display string before splitting
        let urls_display = request.urls.join(", ");
        let mut first_id = String::new();

        // Pre-queue duplicate detection (#510). When enabled, we fetch each
        // mode's albums/tracks via the Apple Music catalog API and rewrite
        // per-mode URL lists so that a song appearing in multiple modes
        // (e.g. on an album AND a compilation) is only downloaded once at
        // the preferred mode. Companion-format downloads are unaffected.
        //
        // Only runs for the first artist URL in the request — batch pastes
        // of multiple artist URLs fall through with per-mode dedup skipped
        // for the secondary URLs (rare case; keeps the code bounded).
        let dedup_plan = if crate::services::duplicate_detector::dedup_enabled_for(
            &settings.duplicate_detection,
            artist_modes,
        ) {
            let first_artist_url = request
                .urls
                .iter()
                .find(|u| u.contains("/artist/"))
                .cloned()
                .unwrap_or_default();
            let parsed = crate::services::apple_music_api::parse_apple_music_url(&first_artist_url);
            if let Some(parsed) = parsed.filter(|p| p.content_type == "artist") {
                // Collect queue / history keys per the configured scope.
                let queued_keys = {
                    let snapshot = {
                        let q = queue.lock().await;
                        q.get_status()
                    };
                    crate::services::duplicate_detector::collect_queued_keys(
                        &snapshot,
                        settings.duplicate_detection.scope,
                        settings.duplicate_detection.key_strategy,
                    )
                };
                let history_keys =
                    crate::services::duplicate_detector::collect_history_keys_with_db_augment(
                        &settings.output_path,
                        settings.duplicate_detection.scope,
                        settings.duplicate_detection.key_strategy,
                        &app,
                    );
                emit_app_log(
                    &app,
                    "Checking for duplicate tracks across selected artist modes…",
                );
                crate::services::duplicate_detector::plan_artist_deduplication(
                    &app,
                    &parsed,
                    &first_artist_url,
                    artist_modes,
                    &settings,
                    &queued_keys,
                    &history_keys,
                )
                .await
            } else {
                None
            }
        } else {
            None
        };

        // Emit per-skipped-track activity log lines. Done before the enqueue
        // block so the log messages appear in chronological order relative
        // to the queue entries that follow.
        if let Some(plan) = &dedup_plan {
            for line in &plan.activity_lines {
                emit_app_log(&app, line);
            }
            if plan.skipped_count > 0 {
                emit_app_log(
                    &app,
                    &format!(
                        "Duplicate detection: {} track(s) skipped across {} mode(s)",
                        plan.skipped_count,
                        artist_modes.len()
                    ),
                );
            }
        }

        {
            let mut q = queue.lock().await;
            for (i, mode) in artist_modes.iter().enumerate() {
                // Clone the request and set the per-download artist override
                let mut split_request = request.clone();
                let overrides = split_request.options.get_or_insert_with(Default::default);
                overrides.artist_auto_select = Some(mode.clone());

                // Apply the dedup plan for this mode, if any.
                if let Some(plan) = &dedup_plan {
                    let mode_plan = plan
                        .per_mode
                        .iter()
                        .find(|(m, _)| m == mode)
                        .map(|(_, p)| p);
                    match mode_plan {
                        Some(crate::services::duplicate_detector::ModePlan::SkipEntirely) => {
                            emit_app_log(
                                &app,
                                &format!(
                                    "Skipping artist mode {} — every track is a duplicate",
                                    mode.display_name()
                                ),
                            );
                            continue;
                        }
                        Some(crate::services::duplicate_detector::ModePlan::TrackUrls(urls)) => {
                            // Replace the artist URL with explicit per-track
                            // URLs; GAMDL will download each as a single
                            // track. Drop --artist-auto-select because it's
                            // meaningless for non-artist URLs.
                            split_request.urls = urls.clone();
                            split_request.urls_rewritten = true;
                            let overrides =
                                split_request.options.get_or_insert_with(Default::default);
                            overrides.artist_auto_select = None;
                        }
                        Some(
                            crate::services::duplicate_detector::ModePlan::FallbackToArtistUrl,
                        )
                        | None => {
                            // Keep the original artist URL + mode override.
                        }
                    }
                }

                if q.has_duplicate_urls(&split_request.urls) {
                    crate::services::history_service::remove_entries_for_urls(
                        &app,
                        &split_request.urls,
                    );
                    let bulleted = split_request
                        .urls
                        .iter()
                        .map(|u| format!("  • {u}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    emit_app_log(
                        &app,
                        &format!("Skipped duplicate queued URL(s):\n{bulleted}"),
                    );
                    continue;
                }

                let queued_urls = split_request.urls.clone();
                let download_id = q.enqueue(split_request, &settings);
                crate::services::history_service::remove_entries_for_urls(&app, &queued_urls);
                log::info!(
                    "Download {download_id} queued (artist mode: {})",
                    mode.to_cli_string()
                );
                if i == 0 || first_id.is_empty() {
                    first_id = download_id;
                }
            }
        }

        if first_id.is_empty() {
            // Every mode was SkipEntirely — report this to the caller as a
            // no-op success with a warning. The frontend will show the
            // duplicate_warning toast and the user sees the activity log.
            let urls_bulleted = if urls_display.contains(", ") {
                urls_display
                    .split(", ")
                    .map(|u| format!("  • {u}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                format!("  • {urls_display}")
            };
            emit_app_log(
                &app,
                &format!(
                    "Nothing queued — every track is already downloaded or queued:\n{urls_bulleted}"
                ),
            );
            return Ok(StartDownloadResult {
                download_id: String::new(),
                duplicate_warning: Some(
                    "All tracks from this artist URL were duplicates and were not re-queued"
                        .to_string(),
                ),
            });
        }

        let queued_bulleted = request
            .urls
            .iter()
            .map(|u| format!("  • {u}"))
            .collect::<Vec<_>>()
            .join("\n");
        emit_app_log(
            &app,
            &format!(
                "Queued ({} artist modes):\n{queued_bulleted}",
                artist_modes.len()
            ),
        );

        let queue_handle = queue.inner().clone();
        download_queue::save_queue_to_disk(&app, &queue_handle).await;

        app.emit("download-queued", &first_id)
            .map_err(|e| format!("Failed to emit event: {e}"))?;

        dispatch_after_enqueue(
            &app,
            &queue_handle,
            settings.auto_start_queue,
            skip_auto_start.unwrap_or(false),
            artist_modes.len(),
        )
        .await;

        return Ok(StartDownloadResult {
            download_id: first_id,
            duplicate_warning: duplicate_warning.clone(),
        });
    }

    // Single-mode path: standard enqueue (also handles single artist_auto_select_multi)

    // If exactly one multi-mode is set and it's an artist URL, apply it as an override
    let mut request = if is_artist_url && artist_modes.len() == 1 {
        let mut req = request;
        let overrides = req.options.get_or_insert_with(Default::default);
        if overrides.artist_auto_select.is_none() {
            overrides.artist_auto_select = Some(artist_modes[0].clone());
        }
        req
    } else {
        request
    };

    // Playlist dedup (#512). When a catalog playlist URL is queued, fetch
    // its tracks via the Apple Music API and filter out any that match
    // song_ids / ISRCs already present in the queue or the download
    // history (per the configured scope). Single-URL requests only —
    // batch pastes go through the more general cross-URL dedup in #513.
    //
    // Like the artist planner, companion-format downloads for the winning
    // tracks are unaffected (dedup operates on track identity, not codec).
    let playlist_warning: Option<String> = if request.urls.len() == 1
        && !matches!(
            settings.duplicate_detection.scope,
            crate::models::settings::DuplicateDetectionScope::Off
        ) {
        let single_url = request.urls[0].clone();
        let parsed = crate::services::apple_music_api::parse_apple_music_url(&single_url);
        let is_playlist = parsed
            .as_ref()
            .is_some_and(|p| p.content_type == "playlist");
        if is_playlist {
            let parsed = parsed.unwrap();
            let queued_keys = {
                let snapshot = {
                    let q = queue.lock().await;
                    q.get_status()
                };
                crate::services::duplicate_detector::collect_queued_keys(
                    &snapshot,
                    settings.duplicate_detection.scope,
                    settings.duplicate_detection.key_strategy,
                )
            };
            let history_keys =
                crate::services::duplicate_detector::collect_history_keys_with_db_augment(
                    &settings.output_path,
                    settings.duplicate_detection.scope,
                    settings.duplicate_detection.key_strategy,
                    &app,
                );
            emit_app_log(&app, "Checking playlist for duplicate tracks…");
            let plan = crate::services::duplicate_detector::plan_playlist_deduplication(
                &app,
                &parsed,
                &settings,
                &queued_keys,
                &history_keys,
            )
            .await;

            if let Some(plan) = plan {
                for line in &plan.activity_lines {
                    emit_app_log(&app, line);
                }
                match plan.plan {
                    crate::services::duplicate_detector::PlaylistPlan::TrackUrls(urls) => {
                        request.urls = urls;
                        request.urls_rewritten = true;
                        emit_app_log(
                            &app,
                            &format!(
                                "Playlist dedup: kept {} track(s), skipped {}",
                                plan.kept_count, plan.skipped_count
                            ),
                        );
                        None
                    }
                    crate::services::duplicate_detector::PlaylistPlan::SkipEntirely => {
                        emit_app_log(
                            &app,
                            "Nothing queued — every track in the playlist is already downloaded or queued",
                        );
                        return Ok(StartDownloadResult {
                            download_id: String::new(),
                            duplicate_warning: Some(
                                "All tracks from this playlist were duplicates and were not re-queued"
                                    .to_string(),
                            ),
                        });
                    }
                    crate::services::duplicate_detector::PlaylistPlan::FallbackToPlaylistUrl => {
                        // No changes to request.urls — GAMDL will handle the full playlist.
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let _ = playlist_warning; // reserved for future UI surfacing

    // Album URL vs history/queue dedup (#514). Covers the "I already
    // downloaded the standard edition, then queued the deluxe edition"
    // case — the bonus tracks get enqueued, the rest are skipped.
    // Only runs for single-URL requests (batch pastes go through #513).
    // Album URLs with `?i=song_id` (single-song selectors) are passed
    // through unchanged.
    let album_warning: Option<String> = if request.urls.len() == 1
        && !matches!(
            settings.duplicate_detection.scope,
            crate::models::settings::DuplicateDetectionScope::Off
        ) {
        let single_url = request.urls[0].clone();
        let parsed = crate::services::apple_music_api::parse_apple_music_url(&single_url);
        let is_album_without_song_selector = parsed
            .as_ref()
            .is_some_and(|p| p.content_type == "album" && p.song_id.is_none());
        if is_album_without_song_selector {
            let parsed = parsed.unwrap();
            let queued_keys = {
                let snapshot = {
                    let q = queue.lock().await;
                    q.get_status()
                };
                crate::services::duplicate_detector::collect_queued_keys(
                    &snapshot,
                    settings.duplicate_detection.scope,
                    settings.duplicate_detection.key_strategy,
                )
            };
            let history_keys =
                crate::services::duplicate_detector::collect_history_keys_with_db_augment(
                    &settings.output_path,
                    settings.duplicate_detection.scope,
                    settings.duplicate_detection.key_strategy,
                    &app,
                );
            // Short-circuit the expensive catalog fetch if there's
            // literally nothing to compare against.
            if queued_keys.is_empty() && history_keys.is_empty() {
                None
            } else {
                emit_app_log(
                    &app,
                    "Checking album against already-queued and previously downloaded tracks…",
                );
                let plan = crate::services::duplicate_detector::plan_album_deduplication(
                    &app,
                    &parsed,
                    &settings,
                    &queued_keys,
                    &history_keys,
                )
                .await;
                if let Some(plan) = plan {
                    for line in &plan.activity_lines {
                        emit_app_log(&app, line);
                    }
                    match plan.plan {
                        crate::services::duplicate_detector::AlbumPlan::TrackUrls(urls) => {
                            request.urls = urls;
                            request.urls_rewritten = true;
                            emit_app_log(
                                &app,
                                &format!(
                                    "Album dedup: kept {} new track(s), skipped {}",
                                    plan.kept_count, plan.skipped_count
                                ),
                            );
                            None
                        }
                        crate::services::duplicate_detector::AlbumPlan::SkipEntirely => {
                            emit_app_log(
                                &app,
                                "Nothing queued — every track in this album is already downloaded or queued",
                            );
                            return Ok(StartDownloadResult {
                                download_id: String::new(),
                                duplicate_warning: Some(
                                    "Every track in this album is already downloaded or queued. Change scope in Settings > Codec & Resolution > Duplicate Detection to download anyway."
                                        .to_string(),
                                ),
                            });
                        }
                        crate::services::duplicate_detector::AlbumPlan::FallbackToAlbumUrl => None,
                    }
                } else {
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };
    let _ = album_warning; // reserved for future UI surfacing

    // Acquire the queue lock and enqueue the download. The lock is scoped
    // to this block to release it before the async process_queue() call,
    // avoiding potential deadlocks.
    let submitted_urls = request.urls.clone();
    let filtered_urls = {
        let q = queue.lock().await;
        q.filter_out_active_duplicate_urls(&request.urls)
    };
    if filtered_urls.is_empty() {
        crate::services::history_service::remove_entries_for_urls(&app, &submitted_urls);
        let urls_bulleted = submitted_urls
            .iter()
            .map(|u| format!("  • {u}"))
            .collect::<Vec<_>>()
            .join("\n");
        emit_app_log(
            &app,
            &format!("Nothing queued — already in Queue:\n{urls_bulleted}"),
        );
        return Ok(StartDownloadResult {
            download_id: String::new(),
            duplicate_warning: Some("This URL is already in the queue".to_string()),
        });
    }
    if filtered_urls.len() != request.urls.len() {
        let skipped = request.urls.len() - filtered_urls.len();
        emit_app_log(
            &app,
            &format!("Skipped {skipped} duplicate queued URL(s) from request"),
        );
        request.urls = filtered_urls;
    }

    let download_id = {
        let mut q = queue.lock().await;
        q.enqueue(request, &settings)
    };
    crate::services::history_service::remove_entries_for_urls(&app, &submitted_urls);

    log::info!("Download {download_id} queued");
    let queued_bulleted = submitted_urls
        .iter()
        .map(|u| format!("  • {u}"))
        .collect::<Vec<_>>()
        .join("\n");
    emit_app_log(&app, &format!("Queued:\n{queued_bulleted}"));

    // Persist the updated queue to disk for crash recovery.
    // This ensures the new item survives an unexpected app close/crash.
    let queue_handle = queue.inner().clone();
    download_queue::save_queue_to_disk(&app, &queue_handle).await;

    // Emit a Tauri event to notify the frontend that the download has been queued.
    // The frontend listens for "download-queued" events to refresh the queue UI.
    app.emit("download-queued", &download_id)
        .map_err(|e| format!("Failed to emit event: {e}"))?;

    dispatch_after_enqueue(
        &app,
        &queue_handle,
        settings.auto_start_queue,
        skip_auto_start.unwrap_or(false),
        1,
    )
    .await;

    Ok(StartDownloadResult {
        download_id,
        duplicate_warning,
    })
}

/// Stops anything that is waiting for the internet on the user's behalf.
///
/// Called whenever the user starts the queue themselves (#1156). Once they have
/// taken over, a watcher still waiting in the background would be both
/// pointless and surprising — it could start the queue again later, after they
/// had decided when it should run.
///
/// Safe to call when nothing is waiting; it simply does nothing.
fn stop_waiting_for_internet(app: &tauri::AppHandle) {
    use tauri::Manager as _;
    app.state::<std::sync::Arc<crate::services::connectivity_watcher::ConnectivityWatcher>>()
        .disarm();
}

/// Decides what happens after downloads have been added to the queue.
///
/// Three outcomes, and they used to be two duplicated `if` statements (#1156):
///
/// * **Start now.** The ordinary case — automatic starting is on and nothing
///   is wrong.
/// * **Wait for the internet.** The connection check failed, so the downloads
///   are queued but not started. This is where the promise "will start when
///   internet is available" is made, so this is where something has to be
///   listening for the connection coming back. Before this existed, nothing
///   was, and the download simply sat there.
/// * **Do nothing.** The user has automatic starting switched off, so nothing
///   should begin on its own. No promise is made, so nothing waits.
///
/// # Arguments
///
/// * `app` -- Used to reach the watcher and write to the activity log.
/// * `queue` -- The download queue.
/// * `auto_start` -- Whether the user wants downloads to begin on their own.
/// * `offline` -- Whether these were queued because the connection check failed.
/// * `queued` -- How many were just added, for the message.
async fn dispatch_after_enqueue(
    app: &tauri::AppHandle,
    queue: &std::sync::Arc<tokio::sync::Mutex<download_queue::DownloadQueue>>,
    auto_start: bool,
    offline: bool,
    queued: usize,
) {
    if !auto_start {
        return;
    }
    if !offline {
        download_queue::process_queue(app.clone(), queue.clone()).await;
        return;
    }
    emit_app_log(
        app,
        &format!(
            "No internet — {queued} download(s) queued. They will start automatically \
             when the connection comes back."
        ),
    );
    use tauri::Manager as _;
    let watcher =
        app.state::<std::sync::Arc<crate::services::connectivity_watcher::ConnectivityWatcher>>();
    let shutdown = app.state::<download_queue::ShutdownSignal>();
    crate::services::connectivity_watcher::arm(
        (*watcher).clone(),
        app.clone(),
        queue.clone(),
        std::sync::Arc::new((*shutdown).clone()),
    );
}

/// Cancels an active or queued download.
///
/// **Frontend caller:** `cancelDownload(downloadId)` in `src/lib/tauri-commands.ts`
///
/// If the download is currently active, the GAMDL subprocess is killed via
/// its stored `Child` process handle. If it's still queued (not yet started),
/// it's moved directly to the Cancelled state without ever spawning a process.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for event emission.
/// * `queue` - Managed download queue state.
/// * `download_id` - The unique ID (UUID) returned by `start_download`.
///   The frontend passes this as `downloadId` (camelCase) and Tauri
///   automatically converts it to `download_id` (`snake_case`).
///   See: <https://v2.tauri.app/develop/calling-rust/#command-arguments>
///
/// # Returns
/// * `Ok(())` - The download was successfully cancelled.
/// * `Err(String)` - The download ID was not found or the item already finished.
///
/// # Errors
/// Returns an error if the download ID was not found or the item has already
/// completed or failed (i.e., it is no longer in a cancellable state).
///
/// # Events Emitted
/// * `"download-cancelled"` - Emitted with the download ID on successful cancellation.
#[tauri::command]
pub async fn cancel_download(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<(), String> {
    log::info!("Cancel requested for download: {download_id}");

    // Acquire lock, attempt cancellation, then release lock.
    // q.cancel() returns true if the item was found and successfully cancelled.
    let cancelled = {
        let mut q = queue.lock().await;
        q.cancel(&download_id)
    };

    if cancelled {
        // Persist the updated queue (cancelled item removed from active set)
        let queue_handle = queue.inner().clone();
        download_queue::save_queue_to_disk(&app, &queue_handle).await;
        // Restart the queue's idle check, in case this was a stuck run.
        kick_queue_after_stop(&app, &queue_handle);

        let short = &download_id[..8.min(download_id.len())];
        emit_app_log(&app, &format!("Cancelled download [{short}]"));

        // Notify the frontend so it can update the item's UI state immediately.
        // We use `let _ =` to ignore emission errors — the cancellation itself
        // already succeeded, so a failed event is non-critical.
        let _ = app.emit("download-cancelled", &download_id);
        Ok(())
    } else {
        // The download ID was not found, or the item has already completed/failed.
        Err(format!(
            "Download {download_id} not found or already finished"
        ))
    }
}

// ============================================================
// Queue reorder commands (#782)
// ============================================================
//
// Four IPC entry points lets the frontend reorder Queued items live,
// while other items are still processing. All four:
//
//   - Acquire the queue Mutex (so they cannot interleave with
//     `next_pending` or any other queue mutation).
//   - Call the matching `DownloadQueue` method.
//   - On a non-no-op move, persist the queue to disk + emit
//     `queue-updated` so the frontend re-fetches.
//   - Emit a `[System]` activity-log entry naming the item and the
//     direction so reorders are traceable.
//
// `Ok(true)` means the queue mutated; `Ok(false)` means the move was
// a no-op (item missing, not Queued, or already at the requested
// position). Errors are reserved for queue-lock failures.

/// Shared body of the four queue-reorder commands below.
///
/// Runs `op` (one of the `DownloadQueue` move methods) while holding the queue
/// lock, and reads a friendly label for the item inside that same lock. When
/// the queue really changed it saves the queue to disk, tells the page with
/// `queue-updated`, and adds a `[System]` line to the activity log. Returns
/// `Ok(true)` if something moved and `Ok(false)` for a no-op.
async fn run_queue_move(
    app: &AppHandle,
    queue: &State<'_, QueueHandle>,
    download_id: &str,
    direction_label: &'static str,
    op: impl FnOnce(&mut crate::services::download_queue::DownloadQueue) -> bool,
) -> Result<bool, String> {
    let (moved, label) = {
        let mut q = queue.lock().await;
        let moved = op(&mut q);
        // Capture a friendly label while we still hold the lock so
        // the activity-log entry says "Black Velvet" not just an ID.
        let label = q
            .friendly_label(download_id)
            .unwrap_or_else(|| download_id.to_string());
        (moved, label)
    };

    if moved {
        let queue_handle = queue.inner().clone();
        crate::services::download_queue::save_queue_to_disk(app, &queue_handle).await;
        let _ = app.emit("queue-updated", ());
        emit_app_log(app, &format!("Reordered: {direction_label} — \"{label}\""));
    }

    Ok(moved)
}

/// Move a `Queued` item to the top of the pending sub-sequence.
/// Returns `true` when the queue changed, `false` when it was a no-op
/// (item not found, not Queued, or already at the top).
#[tauri::command]
pub async fn move_queue_item_to_top(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<bool, String> {
    log::debug!("Queue move-to-top requested for {download_id}");
    run_queue_move(&app, &queue, &download_id, "move to top", |q| {
        q.move_to_top(&download_id)
    })
    .await
}

/// Move a `Queued` item to the bottom of the pending sub-sequence.
#[tauri::command]
pub async fn move_queue_item_to_bottom(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<bool, String> {
    log::debug!("Queue move-to-bottom requested for {download_id}");
    run_queue_move(&app, &queue, &download_id, "move to bottom", |q| {
        q.move_to_bottom(&download_id)
    })
    .await
}

/// Swap a `Queued` item with the `Queued` item immediately above it.
#[tauri::command]
pub async fn move_queue_item_up(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<bool, String> {
    log::debug!("Queue move-up requested for {download_id}");
    run_queue_move(&app, &queue, &download_id, "move up", |q| {
        q.move_up(&download_id)
    })
    .await
}

/// Swap a `Queued` item with the `Queued` item immediately below it.
#[tauri::command]
pub async fn move_queue_item_down(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<bool, String> {
    log::debug!("Queue move-down requested for {download_id}");
    run_queue_move(&app, &queue, &download_id, "move down", |q| {
        q.move_down(&download_id)
    })
    .await
}

/// Retries a failed or cancelled download.
///
/// **Frontend caller:** `retryDownload(downloadId)` in `src/lib/tauri-commands.ts`
///
/// Resets the download item to the Queued state with freshly-loaded settings
/// (in case the user changed quality/format options since the original attempt)
/// and triggers queue processing to start it.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for settings access and event emission.
/// * `queue` - Managed download queue state.
/// * `download_id` - The unique ID of the failed/cancelled download to retry.
///
/// # Returns
/// * `Ok(())` - The download was reset to Queued and queue processing triggered.
/// * `Err(String)` - The download ID was not found, or the item is in a state
///   that cannot be retried (e.g., currently active or already completed).
///
/// # Errors
/// Returns an error if the download ID was not found or the item is not in a
/// retryable state (only Failed and Cancelled items can be retried).
///
/// # Events Emitted
/// * `"download-queued"` - Emitted with the download ID after successful re-queue.
#[tauri::command]
pub async fn retry_download(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<(), String> {
    log::info!("Retry requested for download: {download_id}");

    // Remote feature-availability gate (enqueue seam). A retry is a request
    // to start the download over from the top, so it is new work by the
    // enqueue-seam rule and is gated exactly like `start_download`. Runs at
    // the very top, before the smart-retry peek and before any state
    // mutation, so a refusal leaves the item untouched in its Error state.
    //
    // (Contrast `retry_download_without_wrapper`, which is deliberately NOT
    // gated: it is the automatic continuation of a failure in an already-
    // admitted download, not a fresh admission.)
    {
        let item = {
            let q = queue.lock().await;
            q.get_status()
                .into_iter()
                .find(|item| item.id == download_id)
        };
        if let Some(item) = item.as_ref() {
            let service = service_for_queue_item(item);
            if let Err(message) =
                crate::services::feature_flag_service::service_gate(&app, &service)
            {
                emit_app_log(
                    &app,
                    &format!(
                        "Download refused — {} downloads are paused by a service notice",
                        service.display_name()
                    ),
                );
                return Err(message);
            }
        }
    }

    // Re-load settings so retries pick up any changes the user made
    // (e.g., switching from AAC to ALAC after a failed attempt).
    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();

    // A download that failed because its files are damaged is not downloaded
    // again over them: MeedyaDL repairs them by itself (#1508).
    if queue.lock().await.failed_by_check(&download_id) {
        return Err(DAMAGED_NOT_RETRIED.to_string());
    }

    // Smart retry preview (#667). Peek at what the planner would produce
    // BEFORE mutating queue state, so a "nothing to retry — every track
    // is already on disk" outcome surfaces as a friendly Err message
    // instead of the generic `cannot be retried`. The peek is read-only
    // and doesn't change item state.
    let smart_preview = {
        let q = queue.lock().await;
        q.peek_smart_retry_outcome(&download_id)
    };
    if let Some(crate::services::smart_retry_planner::PlanOutcome::AllPresent { total_tracks }) =
        smart_preview
    {
        emit_app_log(
            &app,
            &format!(
                "Retry refused for [{}]: every track ({total_tracks}) is already \
                 on disk — manifest diff found nothing to re-fetch",
                &download_id[..8.min(download_id.len())],
            ),
        );
        return Err(format!(
            "Nothing to retry — all {total_tracks} track(s) are already on disk. \
             If something changed (e.g. Apple released a new mix), use Settings > \
             General > Smart Re-Download Detection."
        ));
    }

    // Attempt to reset the download item to Queued state.
    // q.retry() returns true only if the item exists and is in a retryable state
    // (Failed or Cancelled).
    let retry_urls = {
        let q = queue.lock().await;
        q.get_status()
            .into_iter()
            .find(|item| item.id == download_id)
            .map(|item| item.urls)
            .unwrap_or_default()
    };

    let retried = {
        let mut q = queue.lock().await;
        q.retry(&download_id, &settings)
    };

    if retried {
        crate::services::history_service::remove_entries_for_urls(&app, &retry_urls);

        // Persist the updated queue (retried item now Queued again)
        let queue_handle = queue.inner().clone();
        download_queue::save_queue_to_disk(&app, &queue_handle).await;

        let short = &download_id[..8.min(download_id.len())];
        emit_app_log(&app, &format!("Retrying download [{short}]"));

        // Notify frontend and kick off queue processing if auto-start is enabled.
        let _ = app.emit("download-queued", &download_id);
        if settings.auto_start_queue {
            download_queue::process_queue(app, queue_handle).await;
        }
        Ok(())
    } else {
        Err(format!("Download {download_id} cannot be retried"))
    }
}

/// Why a retry of a download with damaged files is declined.
const DAMAGED_NOT_RETRIED: &str = "Its files failed their check. MeedyaDL repairs them by \
     itself where it can, and Retry is not offered because it would download over them.";

/// One download that "Retry all failed" left alone, and the plain-English
/// reason why. Sent to the page as part of [`BulkRetryReport`].
#[derive(Debug, serde::Serialize)]
pub struct BulkRetrySkipped {
    pub id: String,
    pub reason: String,
}

/// Summary the page gets back from the bulk retry command: how many ids were
/// asked for, how many were put back in the queue, and which were skipped.
#[derive(Debug, serde::Serialize)]
pub struct BulkRetryReport {
    pub requested: usize,
    pub retried: usize,
    pub skipped: Vec<BulkRetrySkipped>,
}

/// Bulk re-queue every failed download in one IPC round-trip (#835).
///
/// The pre-#835 "Retry All Failed" flow called `retry_download` once
/// per item from the frontend. Each call acquired the queue mutex 3
/// times, peeked the smart-retry planner (manifest file I/O), removed
/// history entries (history.json I/O), persisted the queue to disk
/// (queue.json I/O), emitted a `download-queued` event, and kicked
/// `process_queue` (which acquires the mutex again). With 29 failed
/// items that's ~90 mutex acquisitions, 29 queue.json writes, 29
/// history-rewrite passes, and 29 process_queue invocations — most
/// of which were redundant because the queue worker only needs to
/// see the new state ONCE.
///
/// Result: user reported "Retry All" was unresponsive for several
/// minutes on a 29-item batch.
///
/// This handler does the same per-item work (smart-retry peek,
/// history cleanup, state transition) but **batches the persist /
/// process_queue / event handling**:
///   - Settings loaded once.
///   - Smart-retry peek per item under a single read-lock window.
///   - State transitions under a single write-lock window.
///   - History entries removed once at the end.
///   - Queue persisted to disk once.
///   - `download-queued` events fired per-item so the frontend can
///     re-render each row, plus a single `queue-bulk-retried` event
///     with the full id list for UIs that want a batch hook.
///   - `process_queue` called once.
///
/// **What "skipped" means.** An id doesn't get retried, and is added
/// to `BulkRetryReport.skipped` with a human-readable `reason`
/// instead, in exactly three cases:
///   1. The id isn't in the queue at all any more ("Item not found in
///      queue") — it may have been cleared between the user selecting
///      it and this call running.
///   2. The smart-retry planner already sees every track for this
///      item sitting on disk ("All N track(s) already on disk —
///      nothing to re-fetch") — there is nothing left to fetch, so
///      retrying would just repeat GAMDL for no result.
///   3. The item isn't actually in a retryable state any more ("Item
///      is not in a retryable state") — someone or something else
///      already changed it (finished, cancelled, or retried again)
///      before this batch reached it.
///
/// None of these are treated as failures of the bulk-retry call
/// itself — the call still returns `Ok`, and the frontend shows a
/// precise "X re-queued, Y skipped (reason)" summary built from this
/// list rather than a generic error.
///
/// **Frontend caller:** `retryFailedBulk(ids)` in `src/lib/tauri-commands.ts`.
///
/// # Returns
/// `BulkRetryReport` with per-item success/failure counts and a list
/// of skip reasons. Always `Ok(...)` at the IPC boundary — per-item
/// errors are aggregated in the report, not propagated as IPC failures
/// (one bad ID shouldn't abort the whole batch from the frontend's
/// perspective).
#[tauri::command]
pub async fn retry_failed_bulk(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_ids: Vec<String>,
) -> Result<BulkRetryReport, String> {
    let requested = download_ids.len();
    log::info!("Bulk retry requested for {requested} download(s)");

    if download_ids.is_empty() {
        return Ok(BulkRetryReport {
            requested: 0,
            retried: 0,
            skipped: Vec::new(),
        });
    }

    // Remote feature-availability gate (enqueue seam), evaluated at the top
    // before ANY state mutation. Same rule as `retry_download`: a bulk retry
    // re-admits work into the queue, so a paused service must refuse it.
    //
    // Evaluated across the whole requested batch and refusing the entire
    // call (rather than per-item skipping) matches `start_download`: a
    // partially-refused bulk retry would be reported as "N re-queued, M
    // skipped" in a report the user has to decode, whereas one clear
    // service-level message says exactly what happened.
    {
        let services: Vec<crate::models::media_service::MediaServiceId> = {
            let q = queue.lock().await;
            let mut seen = Vec::new();
            for item in q.get_status() {
                if !download_ids.contains(&item.id) {
                    continue;
                }
                let service = service_for_queue_item(&item);
                if !seen.contains(&service) {
                    seen.push(service);
                }
            }
            seen
        };
        for service in &services {
            if let Err(message) = crate::services::feature_flag_service::service_gate(&app, service)
            {
                emit_app_log(
                    &app,
                    &format!(
                        "Download refused — {} downloads are paused by a service notice",
                        service.display_name()
                    ),
                );
                return Err(message);
            }
        }
    }

    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();

    // Pre-pass: collect URLs + smart-retry peek for every requested
    // id under a single read-lock window. Items the planner says
    // "all tracks already on disk" are skipped here BEFORE we take
    // the write-lock — keeps the write-lock window minimal and lets
    // us report skips with precise reasons.
    let mut skipped: Vec<BulkRetrySkipped> = Vec::new();
    let mut retry_candidates: Vec<(String, Vec<String>)> = Vec::new();
    {
        let q = queue.lock().await;
        let statuses: std::collections::HashMap<String, Vec<String>> =
            q.get_status().into_iter().map(|s| (s.id, s.urls)).collect();
        for id in &download_ids {
            let urls = match statuses.get(id) {
                Some(urls) => urls.clone(),
                None => {
                    skipped.push(BulkRetrySkipped {
                        id: id.clone(),
                        reason: "Item not found in queue".to_string(),
                    });
                    continue;
                }
            };
            if q.failed_by_check(id) {
                skipped.push(BulkRetrySkipped {
                    id: id.clone(),
                    reason: DAMAGED_NOT_RETRIED.to_string(),
                });
                continue;
            }
            // Smart-retry peek — same call `retry_download` makes per-item.
            if let Some(crate::services::smart_retry_planner::PlanOutcome::AllPresent {
                total_tracks,
            }) = q.peek_smart_retry_outcome(id)
            {
                skipped.push(BulkRetrySkipped {
                    id: id.clone(),
                    reason: format!(
                        "All {total_tracks} track(s) already on disk — nothing to re-fetch"
                    ),
                });
                continue;
            }
            retry_candidates.push((id.clone(), urls));
        }
    }

    // Single write-lock window for every state transition. Massively
    // reduces lock contention vs the per-item handler — the worst
    // case is N retries inside one mutex acquisition rather than
    // 3N acquisitions interleaved with file I/O.
    let mut retried_ids: Vec<String> = Vec::new();
    {
        let mut q = queue.lock().await;
        for (id, _urls) in &retry_candidates {
            if q.retry(id, &settings) {
                retried_ids.push(id.clone());
            } else {
                skipped.push(BulkRetrySkipped {
                    id: id.clone(),
                    reason: "Item is not in a retryable state".to_string(),
                });
            }
        }
    }

    // History cleanup batched. The per-URL pass is cheap (in-memory
    // hash-set lookup over the URLs we want to clear) but the
    // history.json rewrite at the end is what saves real time on
    // big batches.
    let all_urls: Vec<String> = retry_candidates
        .iter()
        .filter(|(id, _)| retried_ids.contains(id))
        .flat_map(|(_, urls)| urls.iter().cloned())
        .collect();
    if !all_urls.is_empty() {
        crate::services::history_service::remove_entries_for_urls(&app, &all_urls);
    }

    // Single disk persist. The queue's 500-ms debounce (#456) would
    // collapse rapid per-item writes anyway, but a single explicit
    // save here makes the latency predictable and the on-disk state
    // unambiguous if the process crashes mid-batch.
    let queue_handle = queue.inner().clone();
    if !retried_ids.is_empty() {
        download_queue::save_queue_to_disk(&app, &queue_handle).await;
    }

    // Per-item `download-queued` events so existing frontend listeners
    // (the queue store's `onQueued` reducer) still see each row's
    // re-queue. Plus one summary line in the activity log instead of
    // 29 individual "Retrying download [id]" lines.
    for id in &retried_ids {
        let _ = app.emit("download-queued", id);
    }
    if !retried_ids.is_empty() {
        emit_app_log(
            &app,
            &format!(
                "Bulk retry: re-queued {} item(s){}",
                retried_ids.len(),
                if skipped.is_empty() {
                    String::new()
                } else {
                    format!(" ({} skipped)", skipped.len())
                }
            ),
        );
    }

    // One process_queue kick. The cascade will pick up every newly-
    // Queued item naturally; no need to invoke it per-item.
    if settings.auto_start_queue && !retried_ids.is_empty() {
        download_queue::process_queue(app, queue_handle).await;
    }

    Ok(BulkRetryReport {
        requested,
        retried: retried_ids.len(),
        skipped,
    })
}

/// Retries a failed download with wrapper authentication disabled.
///
/// **Frontend caller:** `retryDownloadWithoutWrapper(downloadId)` in `src/lib/tauri-commands.ts`
///
/// Similar to `retry_download`, but explicitly disables the wrapper
/// system and clears wrapper URLs before re-queueing. This allows
/// users to fall back to cookie-based authentication when the wrapper
/// service is down or misconfigured.
///
/// Only applies to downloads that were originally attempted with wrapper
/// enabled and are in a retryable state (Failed or Cancelled).
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for settings access and event emission.
/// * `queue` - Managed download queue state.
/// * `download_id` - The unique ID of the failed download to retry.
///
/// # Returns
/// * `Ok(())` - The download was reset with wrapper disabled and queue processing triggered.
/// * `Err(String)` - The download ID was not found, not in a retryable state, or wasn't
///   originally attempted with wrapper enabled.
///
/// # Events Emitted
/// * `"download-queued"` - Emitted with the download ID after successful re-queue.
#[tauri::command]
pub async fn retry_download_without_wrapper(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<(), String> {
    log::info!("Retry without wrapper requested for download: {download_id}");

    // Re-load settings so retries pick up any changes the user made
    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();

    // Attempt to reset the download with wrapper disabled.
    // Returns true only if the item exists, is retryable, and was using wrapper.
    let retry_urls = {
        let q = queue.lock().await;
        q.get_status()
            .into_iter()
            .find(|item| item.id == download_id)
            .map(|item| item.urls)
            .unwrap_or_default()
    };

    let retried = {
        let mut q = queue.lock().await;
        q.retry_without_wrapper(&download_id, &settings)
    };

    if retried {
        crate::services::history_service::remove_entries_for_urls(&app, &retry_urls);

        // Persist the updated queue (retried item now Queued again)
        let queue_handle = queue.inner().clone();
        download_queue::save_queue_to_disk(&app, &queue_handle).await;

        let short = &download_id[..8.min(download_id.len())];
        emit_app_log(&app, &format!("Retrying [{short}] without wrapper"));

        // Notify frontend and kick off queue processing if auto-start is enabled.
        let _ = app.emit("download-queued", &download_id);
        if settings.auto_start_queue {
            download_queue::process_queue(app, queue_handle).await;
        }
        Ok(())
    } else {
        Err(format!(
            "Download {download_id} cannot be retried without wrapper (not found, not retryable, or wasn't using wrapper)"
        ))
    }
}

/// Removes a single item from the queue by ID (#685).
///
/// **Frontend caller:** `deleteQueueItem(downloadId)` in `src/lib/tauri-commands.ts`
///
/// Sibling of `cancel_download` (which transitions an active item to
/// `Cancelled` but keeps the row visible) and `clear_all_queue` (bulk).
/// This is the per-item destructive removal — typically used to purge a
/// stubbornly-failing entry from the queue without nuking the rest.
///
/// Active items (`Downloading` / `Processing`) are refused — the caller
/// must `cancel_download` first. The frontend already hides the menu entry
/// for active rows, so this is defense-in-depth against a context-menu
/// race (state changed between menu open and click).
///
/// # Events Emitted
/// * `"queue-item-deleted"` — payload: the deleted download ID. The
///   frontend can listen for this to update lists without a full refetch
///   (the existing 3 s polling fallback also catches it).
#[tauri::command]
pub async fn delete_queue_item(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
    download_id: String,
) -> Result<(), String> {
    log::info!("Delete requested for download: {download_id}");

    let result = {
        let mut q = queue.lock().await;
        q.delete(&download_id)
    };

    match result {
        Ok(true) => {
            // Persist the updated queue (item removed). Mirrors the
            // cancel/retry/clear paths so a crash or quit can't resurrect
            // a deleted row from disk on next startup.
            let queue_handle = queue.inner().clone();
            download_queue::save_queue_to_disk(&app, &queue_handle).await;

            let short = &download_id[..8.min(download_id.len())];
            emit_app_log(&app, &format!("Removed queue item [{short}]"));
            kick_queue_after_stop(&app, &queue_handle);

            // Best-effort frontend notification; the deletion has already
            // landed regardless of whether the event reaches the UI.
            let _ = app.emit("queue-item-deleted", &download_id);
            Ok(())
        }
        Ok(false) => Err(format!("Download {download_id} not found")),
        Err(e) => Err(e),
    }
}

/// Clears all completed, failed, and cancelled items from the queue.
///
/// **Frontend caller:** `clearQueue()` in `src/lib/tauri-commands.ts`
///
/// Removes all items whose state is Completed, Failed, or Cancelled,
/// leaving only Active and Queued items. This is typically called when
/// the user clicks "Clear Finished" in the download queue panel.
///
/// # Arguments
/// * `queue` - Managed download queue state (injected by Tauri).
///
/// # Returns
/// * `Ok(usize)` - The number of items that were removed from the queue.
///
/// # Errors
/// This function is infallible in practice but returns `Result` to satisfy
/// the Tauri IPC command signature convention.
#[tauri::command]
pub async fn clear_queue(app: AppHandle, queue: State<'_, QueueHandle>) -> Result<usize, String> {
    let removed = {
        let mut q = queue.lock().await;
        // clear_finished() drains all terminal-state items and returns the count
        q.clear_finished()
    };

    // Persist the updated queue (or clear the file if nothing remains)
    let queue_handle = queue.inner().clone();
    download_queue::save_queue_to_disk(&app, &queue_handle).await;

    if removed > 0 {
        emit_app_log(&app, &format!("Cleared {removed} item(s) from queue"));
    }

    Ok(removed)
}

/// Clears ALL non-active items from the queue (completed, cancelled,
/// errored, and queued). Active downloads are preserved.
///
/// **Frontend caller:** `clearAllQueue()` in `src/lib/tauri-commands.ts`
///
/// # Returns
/// * `Ok(usize)` - The number of items removed.
#[tauri::command]
pub async fn clear_all_queue(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
) -> Result<usize, String> {
    let removed = {
        let mut q = queue.lock().await;
        q.clear_all()
    };

    let queue_handle = queue.inner().clone();
    download_queue::save_queue_to_disk(&app, &queue_handle).await;

    if removed > 0 {
        emit_app_log(&app, &format!("Cleared all {removed} item(s) from queue"));
        kick_queue_after_stop(&app, &queue_handle);
    }

    Ok(removed)
}

/// Aborts every active and queued download (#620).
///
/// **Frontend caller:** `abortAllDownloads()` in `src/lib/tauri-commands.ts`.
///
/// Per-item cancellation is a click per queue row and leaves the subprocess
/// running until the next cancellation poll tick. For a user who wants to
/// halt a 50-item batch *now*, that's painful. `abort_all_downloads` is the
/// "stop everything" escape hatch:
///
/// 1. Transitions every `Queued` / `Downloading` / `Processing` item to
///    `Cancelled`.
/// 2. The already-running cancellation-poll loops on each active task see
///    the state change on their next tick and kill the subprocess (`Child`
///    already has `kill_on_drop(true)`), exiting the enrichment / companion
///    / lyrics pipelines cleanly.
/// 3. Terminal items (`Complete` / `Cancelled` / `Error`) are untouched so
///    the user keeps their history.
/// 4. The updated queue is persisted to disk and a `"downloads-aborted"`
///    event is emitted carrying the [`AbortSummary`] so the frontend can
///    show a single summary toast instead of N per-item state changes.
///
/// # Arguments
/// * `app` - Tauri handle for event emission + disk persistence.
/// * `queue` - Managed download queue state.
///
/// # Returns
/// An [`AbortSummary`] with per-pre-state counts. The frontend uses this to
/// craft the user-facing toast ("Cancelled 12 queued, stopped 1 downloading").
///
/// # Errors
/// Infallible in practice; `Result` satisfies the Tauri IPC convention.
///
/// # Events Emitted
/// * `"downloads-aborted"` — payload: [`AbortSummary`].
#[tauri::command]
pub async fn abort_all_downloads(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
) -> Result<download_queue::AbortSummary, String> {
    let summary = {
        let mut q = queue.lock().await;
        q.abort_all()
    };

    // Persist the post-abort queue so a crash or accidental quit doesn't
    // leave behind a stale "Downloading" state that would confuse the
    // startup recovery path.
    let queue_handle = queue.inner().clone();
    download_queue::save_queue_to_disk(&app, &queue_handle).await;

    if summary.total() > 0 {
        emit_app_log(
            &app,
            &format!(
                "Aborted queue — cancelled {q} queued, stopped {d} downloading, \
                 stopped {p} processing",
                q = summary.queued_cancelled,
                d = summary.downloading_stopped,
                p = summary.processing_stopped,
            ),
        );
        // Event emission is best-effort; the state change already landed,
        // so a failed emit is non-critical.
        let _ = app.emit("downloads-aborted", &summary);
    }
    // Runs already marked stuck are stopped too; say so, also when normal
    // downloads were stopped by the same Abort.
    if summary.stuck_runs_stopped > 0 {
        let n = summary.stuck_runs_stopped;
        let what = if n == 1 {
            "a download that was marked stuck".to_string()
        } else {
            format!("{n} downloads that were marked stuck")
        };
        // "also" only when the line above was written for normal downloads.
        let also = if summary.total() > 0 { "also " } else { "" };
        emit_app_log(&app, &format!("Aborted: {also}stopped {what}"));
    }
    kick_queue_after_stop(&app, &queue_handle);

    Ok(summary)
}

/// Lets the queue finish if something that was stopped or removed was the
/// last thing keeping it busy (#1432). A stuck run hung in a blocking step
/// may have been the only thing holding "Queue finished" back, and nothing
/// else would look again.
///
/// It only asks "is the queue quiet now?" and, if so, finishes it. It does not
/// run the pre-download checks and never starts anything, so it cannot make a
/// button answer late while offline, and cannot start items that were held on
/// purpose. It runs in the background so the command returns at once.
fn kick_queue_after_stop(app: &AppHandle, queue: &QueueHandle) {
    let app = app.clone();
    let queue = queue.clone();
    tauri::async_runtime::spawn(async move {
        download_queue::finish_queue_if_drained(&app, &queue).await;
    });
}

/// Pauses the queue scheduler — **non-destructive** (#889).
///
/// While paused, no new items are pulled from the `Queued` pool — but
/// items currently `Downloading` / `Processing` continue to
/// completion (the pause flag only gates the start-new-item path).
/// The user can [`resume_queue`] at any time to start pulling items
/// again.
///
/// This is distinct from [`abort_all_downloads`] (#620), which is
/// destructive and cancels every non-terminal item. Pause is the
/// "I'm about to put my laptop to sleep" affordance; abort is
/// "throw this all away".
///
/// **Frontend caller:** `pauseQueue()` in `src/lib/tauri-commands.ts`.
///
/// # Returns
/// `true` if the queue was already paused before this call,
/// `false` if the call transitioned `running → paused`.
///
/// # Events Emitted
/// * `"queue-paused-changed"` — payload: `bool` (the new `is_paused`
///   state) — frontend updates its button label / disabled-state in
///   response.
#[tauri::command]
pub async fn pause_queue(app: AppHandle, queue: State<'_, QueueHandle>) -> Result<bool, String> {
    let was_paused = {
        let mut q = queue.lock().await;
        q.pause()
    };
    if !was_paused {
        emit_app_log(
            &app,
            "Queue paused — running items will complete; no new items will start.",
        );
        let _ = app.emit("queue-paused-changed", true);
    }
    Ok(was_paused)
}

/// Resumes the queue scheduler after a [`pause_queue`] (#889).
///
/// Items in `Queued` state become eligible to start on the next
/// `process_queue` iteration. This function kicks `process_queue`
/// itself before returning so the user doesn't have to wait for
/// some other event (a completion, a startup tick) to nudge the
/// scheduler.
///
/// Idempotent — calling `resume_queue` when the queue is already
/// running is a no-op.
///
/// **Frontend caller:** `resumeQueue()` in `src/lib/tauri-commands.ts`.
///
/// # Returns
/// `true` if the queue was paused before this call (i.e. the call
/// transitioned `paused → running`), `false` if it was already
/// running.
///
/// # Events Emitted
/// * `"queue-paused-changed"` — payload: `bool` — same shape as
///   `pause_queue`.
#[tauri::command]
pub async fn resume_queue(app: AppHandle, queue: State<'_, QueueHandle>) -> Result<bool, String> {
    // Same as starting by hand: the user is driving now, so stop waiting for
    // the internet on their behalf (#1156).
    stop_waiting_for_internet(&app);
    let was_paused = {
        let mut q = queue.lock().await;
        q.resume()
    };
    if was_paused {
        emit_app_log(&app, "Queue resumed — pulling next item.");
        let _ = app.emit("queue-paused-changed", false);
        // Kick the scheduler so the user doesn't have to wait for an
        // unrelated event to nudge it. Fire-and-forget — the actual
        // download spawn happens inside `process_queue`.
        let app_clone = app.clone();
        let queue_handle = queue.inner().clone();
        tokio::spawn(async move {
            download_queue::process_queue(app_clone, queue_handle).await;
        });
    }
    Ok(was_paused)
}

/// Returns `true` when the queue scheduler is paused (#889).
///
/// **Frontend caller:** `isQueuePaused()` in `src/lib/tauri-commands.ts`.
/// Used on app startup to populate the initial Pause/Resume button
/// state — after that, the frontend listens to the
/// `queue-paused-changed` event for updates.
#[tauri::command]
pub async fn is_queue_paused(queue: State<'_, QueueHandle>) -> Result<bool, String> {
    let q = queue.lock().await;
    Ok(q.is_paused())
}

/// Returns the current status of all items in the download queue.
///
/// **Frontend caller:** `getQueueStatus()` in `src/lib/tauri-commands.ts`
///
/// Used by the frontend to render the download queue UI with progress
/// bars, status indicators, and action buttons. The frontend typically
/// polls this command on an interval (or after receiving a download event)
/// to keep the UI synchronized with the backend state.
///
/// # Arguments
/// * `queue` - Managed download queue state (injected by Tauri).
///
/// # Returns
/// * `Ok(QueueStatus)` - Aggregated counts plus per-item status details.
///   This struct is serialized to JSON by Tauri's IPC layer.
///
/// # Errors
/// This function is infallible in practice but returns `Result` to satisfy
/// the Tauri IPC command signature convention.
#[tauri::command]
pub async fn get_queue_status(queue: State<'_, QueueHandle>) -> Result<QueueStatus, String> {
    let q = queue.lock().await;
    // get_counts() returns a tuple of (total, active, queued, completed, failed)
    let (total, active, queued, completed, failed) = q.get_counts();
    // get_status() returns a Vec<QueueItemStatus> with per-item details
    let items = q.get_status();
    // Release the queue lock as soon as possible to avoid holding it while
    // assembling the response struct (reduces resource contention).
    drop(q);

    // Assemble and return the complete queue snapshot
    Ok(QueueStatus {
        total,
        active,
        queued,
        completed,
        failed,
        items,
    })
}

/// Checks the latest GAMDL version available on `PyPI`.
///
/// **Frontend caller:** `checkGamdlUpdate()` in `src/lib/tauri-commands.ts`
///
/// Used by the update checker to notify the user when a new GAMDL
/// version is available. Queries the `PyPI` JSON API at:
///   <https://pypi.org/pypi/gamdl/json>
///
/// It takes the `AppHandle` to ask the installed GAMDL its version. It
/// does not require `State` since it doesn't access
/// any local state or managed resources.
///
/// # Returns
/// * `Ok(String)` - The latest version string (e.g., "2.8.4").
/// * `Err(String)` - Network error or `PyPI` API parsing failure.
///
/// # Errors
/// Returns an error if the HTTP request to `PyPI` fails (network timeout,
/// DNS failure) or if the JSON response cannot be parsed.
#[tauri::command]
pub async fn check_gamdl_update(app: AppHandle) -> Result<String, String> {
    // Delegates to the gamdl_service which handles the HTTP request and
    // JSON parsing of the PyPI API response. The installed version decides
    // which major version is offered, so it is asked for directly (the
    // remembered one is empty until a version check has run), falling back
    // to the remembered one if asking fails.
    let installed = match crate::services::gamdl_service::get_gamdl_version(&app).await {
        Ok(v) => v,
        Err(_) => crate::services::gamdl_capabilities::detected_version(),
    };
    crate::services::gamdl_service::check_latest_gamdl_version(installed.as_deref()).await
}

/// Exports the current download queue to a `.meedyadl` file.
///
/// **Frontend caller:** `exportQueue()` in `src/lib/tauri-commands.ts`
///
/// Opens a native "Save As" dialog with the `.meedyadl` file filter.
/// Only non-terminal items (Queued/Downloading/Processing) are exported.
/// The exported file is a JSON document with the `QueueExportFile` schema.
///
/// # Returns
/// * `Ok(usize)` - The number of items exported.
/// * `Err(String)` - No items to export, dialog cancelled, or write error.
///
/// # Errors
/// Returns an error if:
/// - The queue has no exportable (non-terminal) items.
/// - The user cancels the native save dialog.
/// - JSON serialization fails.
/// - The file system write fails (permissions, disk full, etc.).
/// - The selected file path cannot be resolved.
#[tauri::command]
pub async fn export_queue(app: AppHandle, queue: State<'_, QueueHandle>) -> Result<usize, String> {
    // Import DialogExt at the top of the function body to satisfy
    // clippy::items_after_statements (items must precede statements).
    use tauri_plugin_dialog::DialogExt;

    // Get exportable items (non-terminal)
    let items = {
        let q = queue.lock().await;
        q.get_exportable_items()
    };

    if items.is_empty() {
        return Err("No items to export".to_string());
    }

    let count = items.len();

    // Build the export file structure
    let export_file = download_queue::QueueExportFile {
        version: 1,
        app: "MeedyaDL".to_string(),
        exported_at: crate::utils::time_compat::now_rfc3339(),
        items,
    };

    // Serialize to pretty-printed JSON
    let json = serde_json::to_string_pretty(&export_file)
        .map_err(|e| format!("Failed to serialize queue: {e}"))?;

    // Open a native save dialog with the .meedyadl file filter
    let file_path = app
        .dialog()
        .file()
        .add_filter("MeedyaDL Queue", &["meedyadl"])
        .set_file_name("queue.meedyadl")
        .blocking_save_file();

    match file_path {
        Some(path) => {
            let resolved = path
                .as_path()
                .ok_or_else(|| "Failed to resolve export file path".to_string())?;
            std::fs::write(resolved, &json)
                .map_err(|e| format!("Failed to write export file: {e}"))?;
            let filename = resolved
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("queue.meedyadl");
            log::info!("Exported {count} queue item(s) to file");
            emit_app_log(&app, &format!("Exported {count} item(s) to {filename}"));
            Ok(count)
        }
        None => Err("Export cancelled".to_string()),
    }
}

/// Imports download queue items from a `.meedyadl` file.
///
/// **Frontend caller:** `importQueue()` in `src/lib/tauri-commands.ts`
///
/// Opens a native file picker dialog with the `.meedyadl` file filter.
/// Imported items are enqueued as new downloads and queue processing is
/// started. The queue is persisted to disk after import.
///
/// # Returns
/// * `Ok(usize)` - The number of items imported.
/// * `Err(String)` - Dialog cancelled, invalid file, or parse error.
///
/// # Errors
/// Returns an error if:
/// - The user cancels the native file picker dialog.
/// - The selected file path cannot be resolved.
/// - The file cannot be read (permissions, not found, etc.).
/// - The file contents are not valid `QueueExportFile` JSON.
/// - The schema version is not 1 (unsupported format).
/// - The file contains no items.
#[tauri::command]
pub async fn import_queue(app: AppHandle, queue: State<'_, QueueHandle>) -> Result<usize, String> {
    // Open a native file picker with the .meedyadl file filter
    use tauri_plugin_dialog::DialogExt;
    let file_path = app
        .dialog()
        .file()
        .add_filter("MeedyaDL Queue", &["meedyadl"])
        .blocking_pick_file();

    let Some(path) = file_path else {
        return Err("Import cancelled".to_string());
    };

    // Read and parse the export file
    let resolved = path
        .as_path()
        .ok_or_else(|| "Failed to resolve import file path".to_string())?;
    let json = std::fs::read_to_string(resolved)
        .map_err(|e| format!("Failed to read import file: {e}"))?;

    let export_file: download_queue::QueueExportFile =
        serde_json::from_str(&json).map_err(|e| format!("Invalid queue file format: {e}"))?;

    // Validate schema version
    if export_file.version != 1 {
        return Err(format!(
            "Unsupported queue file version: {} (expected 1)",
            export_file.version
        ));
    }

    if export_file.items.is_empty() {
        return Err("Queue file contains no items".to_string());
    }

    // Check the file's contents before anything is queued (#229).
    let checked = check_imported_queue_items(export_file.items);
    let format_refused = checked.refused;
    let format_over_limit = checked.over_limit;
    let export_items = checked.items;
    if export_items.is_empty() {
        return Err(
            "Nothing imported — none of the items in this file are usable (their links are \
             missing, too long or not web addresses). Check you picked the right file."
                .to_string(),
        );
    }

    // Load current settings for option merging on the importing device
    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();

    // Normalize non-geographic URLs in imported items (same as start_download).
    let items: Vec<_> = export_items
        .into_iter()
        .map(|mut item| {
            item.urls = item
                .urls
                .into_iter()
                .map(|url| crate::services::apple_music_api::normalize_apple_music_url(&url))
                .collect();
            item
        })
        .collect();

    // Remote feature-availability gate (enqueue seam), applied PER ITEM.
    //
    // Import differs deliberately from `start_download` / the retry paths:
    // an import file is a user's archived queue, often spanning services and
    // often months old. Refusing the whole file because one service is
    // paused would mean the user loses the import entirely and has to
    // remember to redo it later. So blocked items are skipped and counted,
    // and everything else imports normally — the summary line tells the user
    // exactly how many were held back.
    //
    // Refuse items whose links are not to a service we download from (#229).
    //
    // This was missing, and it mattered more than it looks. Pasting a link
    // goes through `classify_batch_urls`, which checks the link is to a
    // supported host AND drives two gates: the one that pauses a service
    // across everybody, and the Spotify checks for permission, consent and
    // the daily limit. Importing a queue file went straight past all of that
    // and put the links in the queue.
    //
    // So a queue file — a plain JSON file somebody could be sent — could put
    // any link into somebody's queue, and Spotify links could skip the checks
    // that exist to stop an account being flagged.
    //
    // Items are skipped rather than the whole file refused, matching how the
    // paused-service check just below behaves and for the same reason: an
    // import is often somebody's archived queue from months ago, and losing
    // all of it because one line is wrong helps nobody.
    let before_host_check = items.len();
    let items: Vec<_> = items
        .into_iter()
        .filter(|item| {
            let ok = classify_batch_urls(&item.urls).is_ok();
            if !ok {
                log::info!(
                    "Queue import: skipping an item — its link is not to a service we download from"
                );
            }
            ok
        })
        .collect();
    let unsupported_skipped = before_host_check - items.len();

    // Service is sniffed from each item's URLs (an `ExportedItem` carries
    // only URLs + option overrides); an unrecognised URL is left to the
    // existing downstream validation rather than being gated here.
    let total_items = items.len();
    let items: Vec<_> = items
        .into_iter()
        .filter(|item| {
            let Some(service) = item
                .urls
                .iter()
                .find_map(|url| crate::models::media_service::MediaServiceId::from_url(url))
            else {
                return true;
            };
            crate::services::feature_flag_service::service_gate(&app, &service)
                .inspect_err(|_| {
                    log::info!(
                        "Queue import: skipping item for paused service {}",
                        service.display_name()
                    );
                })
                .is_ok()
        })
        .collect();
    let paused_skipped = total_items - items.len();

    if items.is_empty() {
        // Nothing survived. Returning an error rather than a count of zero is
        // what puts the reason in front of the user — an "imported 0 items"
        // success reads as a broken file.
        //
        // Which reason matters: "wait and try again" and "this file is not
        // for MeedyaDL" call for completely different things from the person
        // reading it (#229).
        return Err(if unsupported_skipped > 0 && paused_skipped == 0 {
            "Nothing imported — none of the links in this file are to a service MeedyaDL \
             downloads from. Check you picked the right file."
                .to_string()
        } else if paused_skipped > 0 && unsupported_skipped == 0 {
            "Nothing imported — every item in this file is for a download service that is \
             temporarily paused. It will come back automatically; try the import again then."
                .to_string()
        } else {
            format!(
                "Nothing imported — {paused_skipped} item(s) are for a service that is \
                 temporarily paused, and {unsupported_skipped} are not links to a service \
                 MeedyaDL downloads from."
            )
        });
    }

    // Import items into the queue. The lock is acquired inline and
    // released immediately after import_items() returns, avoiding
    // unnecessary resource contention (clippy::significant_drop_tightening).
    let count = queue.lock().await.import_items(items, &settings).len();

    // Persist the updated queue
    let queue_handle = queue.inner().clone();
    download_queue::save_queue_to_disk(&app, &queue_handle).await;

    // Notify the frontend that items were imported
    let _ = app.emit("queue-imported", count);

    let filename = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("queue file");
    log::info!("Imported {count} queue item(s) from file");
    // The paused-service skip count is appended to the same summary line so
    // the user sees "why is this fewer items than I exported?" in one place.
    let paused_suffix = if paused_skipped > 0 {
        format!(" — {paused_skipped} item(s) skipped — downloads for a paused service")
    } else {
        String::new()
    };
    // Say so when links were refused, rather than letting the count quietly
    // come up short and look like a broken file.
    let unsupported_suffix = if unsupported_skipped > 0 {
        format!(
            " — {unsupported_skipped} item(s) skipped — not links to a service MeedyaDL downloads from"
        )
    } else {
        String::new()
    };
    let format_suffix = if format_refused + format_over_limit > 0 {
        format!(
            " — {} item(s) skipped — unusable links or more than {MAX_IMPORTED_ITEMS} items",
            format_refused + format_over_limit
        )
    } else {
        String::new()
    };
    emit_app_log(
        &app,
        &format!(
            "Imported {count} item(s) from {filename}{paused_suffix}{unsupported_suffix}{format_suffix}"
        ),
    );

    // Start processing the imported items if auto-start is enabled.
    if settings.auto_start_queue {
        download_queue::process_queue(app, queue_handle).await;
    }

    Ok(count)
}

/// Manually triggers download queue processing.
///
/// **Frontend caller:** `processQueue()` in `src/lib/tauri-commands.ts`
///
/// Used when `auto_start_queue` is disabled and the user wants to start
/// processing queued items from the Queue page. Also useful in auto mode
/// if processing stalled for any reason.
///
/// This is a no-op if no items are in the Queued state or if the
/// concurrency limit is already reached.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for subprocess management and event emission.
/// * `queue` - Managed download queue state (injected by Tauri).
///
/// # Returns
/// * `Ok(())` - Queue processing was triggered successfully.
///
/// # Errors
/// This function is infallible in practice but returns `Result` to satisfy
/// the Tauri IPC command signature convention.
#[tauri::command]
pub async fn process_queue_manual(
    app: AppHandle,
    queue: State<'_, QueueHandle>,
) -> Result<(), String> {
    // The user has taken over, so stop anything waiting for the internet on
    // their behalf (#1156). Without this, the watcher would keep checking and
    // could start the queue a second time later.
    stop_waiting_for_internet(&app);
    log::info!("Manual queue processing triggered");
    emit_app_log(&app, "Queue processing started (manual)");
    let queue_handle = queue.inner().clone();
    download_queue::process_queue(app, queue_handle).await;
    Ok(())
}

/// Entry payload for activity log export (received from frontend).
///
/// The activity log entries live in the frontend Zustand store
/// (`activityStore.ts`) and are passed to this command for formatting
/// and writing to a file.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ActivityLogExportEntry {
    /// Unique download ID this log line belongs to
    pub download_id: String,
    /// Output stream: "stdout" or "stderr"
    pub stream: String,
    /// Raw line content from GAMDL subprocess
    pub line: String,
    /// ISO 8601 timestamp (UTC) when the line was emitted
    pub timestamp: String,
}

/// Formats an ISO 8601 timestamp to a short HH:MM:SS string for the export file.
fn format_timestamp_short(iso: &str) -> String {
    crate::utils::time_compat::parse_rfc3339(iso)
        .map_or_else(|| iso.to_string(), crate::utils::time_compat::hms)
}

/// Exports activity log entries to a `.log` file via a native save dialog.
///
/// **Frontend caller:** `exportActivityLog(entries)` in `src/lib/tauri-commands.ts`
///
/// Activity log entries are maintained in the frontend Zustand store and
/// passed to this command for formatting and writing. Each entry is
/// formatted as: `[HH:MM:SS] [download_id_prefix] [stream] line_content`
///
/// # Arguments
/// * `app` - The Tauri app handle (for dialog access)
/// * `entries` - Vec of activity log entries from the frontend store
///
/// # Returns
/// * `Ok(usize)` - Number of lines exported
/// * `Err(String)` if the dialog is cancelled, serialization fails, or I/O fails
#[tauri::command]
pub async fn export_activity_log(
    app: AppHandle,
    entries: Vec<ActivityLogExportEntry>,
) -> Result<usize, String> {
    use tauri_plugin_dialog::DialogExt;

    if entries.is_empty() {
        return Err("No log entries to export".to_string());
    }

    let count = entries.len();

    // Format entries as human-readable text lines
    let mut lines = Vec::with_capacity(count + 3);
    lines.push(format!(
        "MeedyaDL Activity Log -- Exported {}",
        crate::utils::time_compat::ymd_hms(crate::utils::time_compat::now_local_or_utc())
    ));
    lines.push(format!("{count} entries"));
    lines.push(String::new()); // blank separator

    for entry in &entries {
        let time = format_timestamp_short(&entry.timestamp);
        let id_prefix = if entry.download_id == "system" {
            "System"
        } else if entry.download_id.len() > 8 {
            &entry.download_id[..8]
        } else {
            &entry.download_id
        };
        lines.push(format!(
            "[{}] [{}] [{}] {}",
            time, id_prefix, entry.stream, entry.line
        ));
    }

    let text = lines.join("\n");

    // Open native save dialog with .log filter.
    // Filename includes the current date/time for easy identification.
    let default_name = format!(
        "MeedyaDL-activity-log_{}.log",
        crate::utils::time_compat::export_stamp(crate::utils::time_compat::now_local_or_utc())
    );
    let file_path = app
        .dialog()
        .file()
        .add_filter("Log File", &["log"])
        .set_file_name(&default_name)
        .blocking_save_file();

    match file_path {
        Some(path) => {
            let resolved = path
                .as_path()
                .ok_or_else(|| "Failed to resolve export file path".to_string())?;
            std::fs::write(resolved, text).map_err(|e| format!("Failed to write log file: {e}"))?;
            log::info!("Exported {count} activity log entries to file");
            Ok(count)
        }
        None => Err("Export cancelled".to_string()),
    }
}

/// Imports a `.meedyadl` manifest file via a native open dialog.
///
/// **Frontend caller:** `importManifest()` in `src/lib/tauri-commands.ts`
///
/// Parses the manifest and returns the source URLs for the frontend
/// to populate the download form. Supports both single-source and
/// multi-platform manifests (returns all source URLs).
///
/// # Returns
/// * `Ok(Vec<String>)` - List of download URLs from the manifest sources
/// * `Err(String)` if the dialog is cancelled, file is invalid, or I/O fails
#[tauri::command]
pub async fn import_manifest(app: AppHandle) -> Result<Vec<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let file_path = app
        .dialog()
        .file()
        .add_filter("MeedyaDL Manifest", &["meedyadl"])
        .blocking_pick_file();

    match file_path {
        Some(path) => {
            let resolved = path
                .as_path()
                .ok_or_else(|| "Failed to resolve manifest file path".to_string())?;
            // The page tells these failures apart by their wording (#1220).
            let urls = crate::models::manifest::read_manifest_links(resolved)?;

            log::info!("Imported manifest with {} source(s)", urls.len());
            Ok(urls)
        }
        None => Err("Import cancelled".to_string()),
    }
}

/// Result of scanning a folder for manifest files (#456).
///
/// Each entry represents one discovered `manifest.meedyadl` file with
/// metadata extracted for display in the UI.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ScannedManifest {
    /// Path to the manifest file on disk
    pub manifest_path: String,
    /// Album directory containing the manifest
    pub album_dir: String,
    /// Source URLs extracted from the manifest
    pub urls: Vec<String>,
    /// Platform (e.g., "apple-music")
    pub platform: Option<String>,
    /// Artist name (from album directory structure)
    pub artist: Option<String>,
    /// Album name (from album directory name)
    pub album: Option<String>,
    /// When this source was last downloaded
    pub downloaded_at: Option<String>,
    /// Track count from the manifest
    pub track_count: usize,
    /// Current codec detected from files on disk (e.g., "aac", "alac") (#380)
    pub current_codec: Option<String>,
    /// Number of audio files in the album directory
    pub audio_file_count: usize,
    /// Apple Music lastModifiedDate from the manifest — used for content
    /// refresh detection (#380). If the current API response has a newer
    /// date, the album may have been updated (mix corrections, remasters,
    /// added tracks, Apple Digital Master certification).
    pub last_modified_date: Option<String>,
    /// The album folder's name, or one of its audio files' names, carries a
    /// label MeedyaDL adds after a download (`[Explicit]` / `[Clean]`, or a
    /// format such as `[Lossless]`). A re-download writes the plain names
    /// GAMDL uses, so it may add a second copy beside these files; the
    /// Library page warns before queueing.
    #[serde(default)]
    pub has_labelled_names: bool,
}

/// Whether a name ends with a label MeedyaDL adds after a download: the
/// advisory `[Explicit]` / `[Clean]`, or a format suffix from the codec
/// registry (`[Lossless]`, `[Dolby Atmos]`, …).
pub(crate) fn name_carries_meedyadl_label(name: &str) -> bool {
    let trimmed = name.trim_end();
    let mut labels: Vec<&str> = vec!["[Explicit]", "[Clean]"];
    labels.extend(crate::services::metadata_tag_service::registry_codec_suffixes());
    labels.iter().any(|l| trimmed.ends_with(&format!(" {l}")))
}

/// Whether the album folder or any of its audio files carries a MeedyaDL
/// label ([`name_carries_meedyadl_label`]).
fn album_has_labelled_names(album_dir: &std::path::Path) -> bool {
    let folder = album_dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name_carries_meedyadl_label(folder) {
        return true;
    }
    crate::services::metadata_tag_service::collect_m4a_files(&album_dir.to_string_lossy())
        .iter()
        .filter_map(|p| p.file_stem().and_then(|s| s.to_str()))
        .any(name_carries_meedyadl_label)
}

/// Recursively scan a directory for `manifest.meedyadl` files and return
/// metadata from each discovered manifest (#456).
///
/// Opens a native folder picker dialog, then walks the selected directory
/// tree looking for `manifest.meedyadl` (and legacy `.meedyadl`) files.
/// For each found manifest, extracts the source URLs, platform, download
/// date, and track count. Also infers artist/album names from the directory
/// structure (GAMDL's `Artist/Album/` convention).
///
/// Used by the "Re-download from Folder" feature to let users point at an
/// existing music library and re-queue downloads for metadata correction
/// or quality upgrades.
///
/// # Returns
/// * `Ok(Vec<ScannedManifest>)` — Manifests found (may be empty)
/// * `Err(String)` — Folder picker cancelled or I/O error
#[tauri::command]
pub async fn scan_folder_for_manifests(app: AppHandle) -> Result<Vec<ScannedManifest>, String> {
    use tauri_plugin_dialog::DialogExt;

    let folder = app.dialog().file().blocking_pick_folder();

    let folder_path = match folder {
        Some(path) => path
            .as_path()
            .ok_or_else(|| "Failed to resolve folder path".to_string())?
            .to_path_buf(),
        None => return Err("Folder selection cancelled".to_string()),
    };

    log::info!("Scanning folder for manifests: {}", folder_path.display());

    let results = scan_for_manifests(&folder_path);

    log::info!(
        "Found {} manifest(s) in {}",
        results.len(),
        folder_path.display()
    );

    // #892 retroactive cleanup: walk every discovered album folder and
    // remove duplicate `Cover.<ext>` files left over from pre-#909d2c06
    // downloads (the bug where companion downloads wrote a fresh
    // `Cover.<ext>` after the primary's rename already produced
    // `<stem>.<ext>`). This is a conservative pass — only deletes
    // confirmed duplicates, never renames a lone `Cover.<ext>`.
    let cover_stem = crate::services::config_service::load_settings(&app)
        .ok()
        .map(|s| s.cover_art_name.to_filename_stem().to_string())
        .unwrap_or_else(|| "FrontCover".to_string());
    let mut total_cleaned: usize = 0;
    if cover_stem != "Cover" {
        for manifest in &results {
            let album_path = std::path::Path::new(&manifest.album_dir);
            total_cleaned += crate::services::download_queue::cleanup_duplicate_cover_art(
                album_path,
                &cover_stem,
            );
        }
    }

    let cleanup_suffix = if total_cleaned > 0 {
        format!(" — cleaned {total_cleaned} duplicate Cover.<ext> file(s) (#892)")
    } else {
        String::new()
    };

    crate::utils::activity_log::emit_app_log(
        &app,
        &format!(
            "Folder scan: found {} manifest(s) in {}{cleanup_suffix}",
            results.len(),
            folder_path.display(),
        ),
    );

    Ok(results)
}

/// Recursively scan a folder for `manifest.meedyadl` (or legacy `.meedyadl`)
/// files, parse each into a [`ScannedManifest`], and return the collection
/// for the Library Scan UI.
///
/// Migrated to [`walk_dir_depth`] in #716 finding #1 — previously this was a
/// hand-rolled recursive walker (`scan_dir_for_manifests_recursive`) that
/// duplicated the depth-limited `read_dir` boilerplate present in 5+ other
/// callsites. The 10-level depth cap is preserved (matches the documented
/// max for library scans — see `walk_dir_depth` doc on `max_depth = 10`).
///
/// Visitor returns `None` for any entry that isn't a parseable manifest with
/// at least one source URL — this preserves the original "skip empty-source
/// manifests entirely" behaviour without introducing a sentinel variant.
fn scan_for_manifests(base: &std::path::Path) -> Vec<ScannedManifest> {
    crate::utils::fs_walk::walk_dir_depth(base, 10, parse_manifest_at_path)
}

/// Visitor for [`scan_for_manifests`]: turns a single filesystem entry into
/// `Some(ScannedManifest)` if it's a parseable manifest with at least one
/// source URL, `None` otherwise. Pulled out as a free function so the
/// closure handed to `walk_dir_depth` stays a one-liner.
fn parse_manifest_at_path(path: &std::path::Path) -> Option<ScannedManifest> {
    if !path.is_file() {
        return None;
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if file_name != "manifest.meedyadl" && file_name != ".meedyadl" {
        return None;
    }

    let contents = std::fs::read_to_string(path)
        .inspect_err(|_| log::debug!("Failed to read manifest: {}", path.display()))
        .ok()?;

    let manifest = serde_json::from_str::<crate::models::manifest::ManifestFile>(&contents)
        .inspect_err(|_| log::debug!("Failed to parse manifest: {}", path.display()))
        .ok()?;

    let source = manifest.sources.first();

    // Infer artist/album from directory structure:
    // base/Artist/Album/manifest.meedyadl → parent = Album, grandparent = Artist
    let album_dir = path.parent()?;
    let album_name = album_dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from);
    let artist_name = album_dir
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(String::from);

    let urls: Vec<String> = manifest.sources.iter().map(|s| s.url.clone()).collect();
    if urls.is_empty() {
        return None;
    }

    let track_count = source.map(|s| s.tracks.len()).unwrap_or(0);
    let (current_codec, audio_file_count) = detect_album_codec(album_dir);

    Some(ScannedManifest {
        manifest_path: path.to_string_lossy().to_string(),
        album_dir: album_dir.to_string_lossy().to_string(),
        urls,
        platform: source.map(|s| s.platform.clone()),
        artist: artist_name,
        album: album_name,
        downloaded_at: source.map(|s| s.downloaded_at.clone()),
        track_count,
        current_codec,
        audio_file_count,
        last_modified_date: source.and_then(|s| s.last_modified_date.clone()),
        has_labelled_names: album_has_labelled_names(album_dir),
    })
}

// ============================================================
// Legacy sibling-folder merge (#789) — IPC surface
// ============================================================
//
// Three commands wrap the `legacy_folder_merge` service's
// detect → preview → execute pipeline so the frontend Library
// Scan UI can offer pre-#528 users a one-shot cleanup.
//
// All three are opt-in (user clicks a button); none auto-run on
// startup. Real on-disk file moves only happen inside
// `execute_legacy_folder_merge` and only after the user has
// reviewed the preview.

/// Walk a user-selected folder for sibling pairs that should be
/// merged (e.g. `Album/` + `Album [Explicit]/`). Defensive — the
/// service verifies the un-suffixed sibling's `rtng` atom matches
/// the other sibling's advisory suffix before accepting a pair.
///
/// Returns an empty Vec when no pairs are detected — the frontend
/// shows "no legacy pairs found" rather than a banner.
#[tauri::command]
pub async fn detect_legacy_folder_pairs(
    folder_path: String,
) -> Result<Vec<crate::services::legacy_folder_merge::SiblingPair>, String> {
    log::info!("Scanning for legacy sibling-folder pairs at: {folder_path}");
    let path = std::path::Path::new(&folder_path);
    if !path.is_dir() {
        return Err(format!(
            "Path is not a directory or does not exist: {folder_path}"
        ));
    }
    let pairs = crate::services::legacy_folder_merge::detect_sibling_pairs(path);
    log::info!("Detected {} legacy sibling-folder pair(s)", pairs.len());
    Ok(pairs)
}

/// Dry-run a merge — returns file counts, potential collisions,
/// and whether manifests will be merged, WITHOUT touching disk.
/// Powers the confirmation UI before [`execute_legacy_folder_merge`].
#[tauri::command]
pub async fn preview_legacy_folder_merge(
    pair: crate::services::legacy_folder_merge::SiblingPair,
) -> Result<crate::services::legacy_folder_merge::MergePreview, String> {
    crate::services::legacy_folder_merge::preview_merge(&pair)
}

/// Perform the merge. Renames source-folder audio + sidecars to
/// add the advisory suffix, moves all files into the suffixed
/// destination via `fs_safe::safe_rename` (auto-disambiguates
/// collisions), merges `.meedyadl` manifests, and removes the
/// source folder if empty after.
///
/// Returns a structured report the UI can surface ("moved N audio,
/// M sidecars, K disambiguated, manifest merged"). Non-fatal
/// warnings are in `report.warnings`.
#[tauri::command]
pub async fn execute_legacy_folder_merge(
    app: AppHandle,
    pair: crate::services::legacy_folder_merge::SiblingPair,
) -> Result<crate::services::legacy_folder_merge::MergeReport, String> {
    log::info!(
        "Executing legacy folder merge: {} + {}",
        pair.unsuffixed_path.display(),
        pair.suffixed_path.display()
    );
    let report = crate::services::legacy_folder_merge::execute_merge(&pair)?;

    // Surface a brief summary in the in-app activity log so the
    // user has a paper trail outside the modal.
    let summary = format!(
        "Legacy folder merge: \"{}\" — moved {} audio + {} sidecars + {} other ({} disambiguated, manifest {}, source folder {})",
        report.pair.album_basename,
        report.audio_moved,
        report.sidecars_moved,
        report.other_moved,
        report.collisions_disambiguated.len(),
        if report.manifest_merged { "merged" } else { "skipped" },
        if report.source_folder_removed { "removed" } else { "left in place" },
    );
    emit_app_log(&app, &summary);
    if let Some(notice) = crate::services::legacy_folder_merge::temporary_files_notice(&report) {
        emit_app_log(&app, &notice);
    }
    for w in &report.warnings {
        log::warn!("Legacy folder merge warning: {w}");
        emit_app_log(&app, &format!("Legacy folder merge: {w}"));
    }

    Ok(report)
}

/// Checks whether a URL was previously downloaded and returns change
/// Detect the codec of the first M4A file in an album directory (#380).
///
/// Reads the `MeedyaMeta:SourceCodec` or `com.apple.iTunes:isLossless` tag
/// from the first `.m4a` file found. Returns `(codec_name, audio_file_count)`.
fn detect_album_codec(album_dir: &std::path::Path) -> (Option<String>, usize) {
    let mut count = 0;
    let mut codec: Option<String> = None;

    let Ok(entries) = std::fs::read_dir(album_dir) else {
        return (None, 0);
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !ext.eq_ignore_ascii_case("m4a") && !ext.eq_ignore_ascii_case("m4v") {
            continue;
        }
        count += 1;

        // Only detect codec from the first file
        if codec.is_some() {
            continue;
        }

        if let Ok(tag) = mp4ameta::Tag::read_from_path(&path) {
            // Try MeedyaMeta:SourceCodec first (written by MeedyaDL enrichment)
            let source_codec = tag
                .strings_of(&mp4ameta::FreeformIdent::new_static(
                    "MeedyaMeta",
                    "SourceCodec",
                ))
                .next()
                .map(String::from);

            if let Some(c) = source_codec {
                codec = Some(c);
            } else {
                // Fallback: check isLossless tag
                let is_lossless = tag
                    .strings_of(&mp4ameta::FreeformIdent::new_static(
                        "com.apple.iTunes",
                        "isLossless",
                    ))
                    .next()
                    .map(|s| s.to_string());

                codec = match is_lossless.as_deref() {
                    Some("true") => Some("alac".to_string()),
                    Some("false") => Some("aac".to_string()),
                    _ => None,
                };
            }
        }
    }

    (codec, count)
}

/// detection metadata for smart re-download detection (#263).
///
/// Looks up the URL in download history. If found, returns the download
/// date and title. The frontend uses this to inform the user before
/// re-downloading. The actual `lastModifiedDate` comparison happens
/// after the API metadata is fetched during enrichment.
///
/// # Returns
/// * `Ok(Some(info))` - URL was previously downloaded; includes date + title
/// * `Ok(None)` - URL not in download history (first download)
/// * `Err` - History service error
#[tauri::command]
pub async fn check_redownload_status(
    app: AppHandle,
    url: String,
) -> Result<Option<RedownloadInfo>, String> {
    // #875 M2 DB-backed fast path. The SQLite download index is an
    // indexed lookup (~1ms) vs the history.json scan that allocates a
    // Vec<HistoryEntry> + walks linearly. If the DB lookup succeeds we
    // return immediately. JSON fallback runs on:
    //   * any DB error (open / corrupt / locked)
    //   * Ok(None) from the DB — the row genuinely isn't there yet,
    //     so we still check history.json in case it's a freshly
    //     downloaded item that hasn't been ingested or M3-dual-written
    //     to the DB yet.
    let db_path = crate::utils::platform::get_app_data_dir(&app).join("meedyadl.db");
    // The index does not record whether a download succeeded. When History
    // knows this link only as failed (for instance it failed its file
    // check), the index must not call it already downloaded (#1583). Links
    // are compared in the same normalised form History uses for repeats, so
    // a differently written copy of the same link counts.
    let history = crate::services::history_service::list_history(&app);
    let failed_in_history =
        crate::services::history_service::is_known_only_as_failed(&history, &url);
    if db_path.exists() && !failed_in_history {
        match crate::services::download_index::queries::find_download_by_url(&db_path, &url) {
            Ok(Some(row)) => {
                return Ok(Some(RedownloadInfo {
                    downloaded_at: row.downloaded_at,
                    title: row.title,
                    album: row.album,
                }));
            }
            Ok(None) => {
                // Fall through to JSON fallback — see comment above.
            }
            Err(e) => {
                log::debug!(
                    "Download-index lookup for redownload-status failed (non-fatal, falling back to history.json): {e}"
                );
            }
        }
    }

    let previous = crate::services::history_service::previous_success(&history, &url);

    Ok(previous.map(|entry| RedownloadInfo {
        downloaded_at: entry.completed_at.clone(),
        title: entry.title.clone(),
        album: entry.album.clone(),
    }))
}

/// Result of a Library Scan smart-retry diff (Phase 5b, #717; Phase 2
/// of 5b in #766 added `PartialCodecs`).
///
/// Mirrors the four [`crate::services::smart_retry_planner::PlanOutcome`]
/// variants but uses a TypeScript-friendly tagged-union shape so the
/// Library Scan UI can render "X of Y missing" / "N codec(s) missing"
/// / "All present" / "Cannot diff" badges per row without re-implementing
/// the variant inspection on every frontend re-render.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LibraryScanDiff {
    /// Manifest produced a precise per-track URL list — at least one
    /// track is missing.
    Plan {
        missing_tracks: usize,
        total_tracks: usize,
    },
    /// Every track is present in *some* codec variant, but the
    /// manifest's `companion_tiers` plan records at least one
    /// codec tier with no matching files on disk (e.g. companion
    /// tiers timed out after the primary landed; #766).
    PartialCodecs {
        /// Canonical codec-registry IDs (e.g. `"aac-hq"`, `"aac-mq"`).
        missing_codecs: Vec<String>,
        total_tracks: usize,
    },
    /// Manifest was found and every track is on disk. No retry needed.
    AllPresent { total_tracks: usize },
    /// Manifest missing, malformed, or no source matched. UI should
    /// render a neutral "Cannot diff" badge.
    NotApplicable,
}

/// Diffs a single scanned manifest against its on-disk state to
/// determine whether tracks are missing (Phase 5b of #717 Library
/// Scan UX).
///
/// Wraps `services::smart_retry_planner::plan_retry`. The Library
/// Scan page calls this once per `ScannedManifest` to populate per-row
/// "missing tracks" badges. Cheap (filesystem ops only — no network),
/// safe to run synchronously per row from the frontend.
///
/// # Arguments
/// * `album_dir` - The album directory path (the parent of the
///   `manifest.meedyadl` file). Comes directly from
///   [`ScannedManifest::album_dir`].
/// * `source_url` - The manifest source URL to diff against. Comes
///   from `ScannedManifest::urls[0]`. Manifests can carry multiple
///   sources (Apple Music + Spotify of the same album); the URL
///   selects which one to plan against.
#[tauri::command]
pub async fn diff_library_scan_manifest(
    album_dir: String,
    source_url: String,
) -> Result<LibraryScanDiff, String> {
    use crate::services::smart_retry_planner::{plan_retry, PlanOutcome};
    let outcome = plan_retry(std::path::Path::new(&album_dir), &source_url);
    Ok(match outcome {
        PlanOutcome::Plan(plan) => LibraryScanDiff::Plan {
            missing_tracks: plan.missing_tracks,
            total_tracks: plan.total_tracks,
        },
        PlanOutcome::PartialCodecs(plan) => LibraryScanDiff::PartialCodecs {
            missing_codecs: plan.missing_codecs,
            total_tracks: plan.total_tracks,
        },
        PlanOutcome::AllPresent { total_tracks } => LibraryScanDiff::AllPresent { total_tracks },
        PlanOutcome::NotApplicable => LibraryScanDiff::NotApplicable,
    })
}

/// Apple Music `lastModifiedDate` freshness result for a single
/// Library Scan row (Phase 5c, #717).
///
/// `manifest_date` was recorded at the time of the original download
/// (stored in `manifest.meedyadl`'s `last_modified_date` field). The
/// IPC fetches the current value via the Apple Music Catalog API and
/// returns one of three states:
///
/// - **Fresh** — manifest's date matches Apple's current value;
///   nothing has changed upstream since the user downloaded.
/// - **Updated** — Apple now reports a newer `lastModifiedDate`. The
///   album may have gained tracks, swapped a mix (Atmos added, mix
///   correction), or earned the Apple Digital Master certification.
///   UI surfaces a "Content updated" badge so the user can choose to
///   re-download.
/// - **Unknown** — MusicKit credentials missing, network failure, the
///   URL parser couldn't extract an album ID, or the manifest had no
///   recorded date to compare against. UI shows nothing (this is the
///   expected resting state for users without credentials).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LibraryScanFreshness {
    /// Apple's current `lastModifiedDate` matches the manifest.
    Fresh { current_date: String },
    /// Apple now reports a newer `lastModifiedDate` than the manifest.
    Updated {
        manifest_date: String,
        current_date: String,
    },
    /// Compare wasn't possible — credentials missing, API error, etc.
    /// Carries a short reason for the activity log / diagnostics.
    Unknown { reason: String },
}

/// Phase 5c (#717): per-row Apple Music `lastModifiedDate` freshness
/// check for the Library Scan page.
///
/// Hits the Apple Music Catalog API for the URL's album ID and
/// compares the API's `lastModifiedDate` against the manifest-recorded
/// value (`ScannedManifest::last_modified_date` from the v1.0.1 scan).
///
/// **Cost**: one HTTP request per call. The frontend rate-limits the
/// dispatch to keep large libraries from saturating the API; see
/// `LibraryScanPage.tsx`.
///
/// Returns `Unknown` rather than `Err` for the typical "user has no
/// MusicKit credentials" case — this is the expected resting state
/// for most users and shouldn't surface as an error toast.
#[tauri::command]
pub async fn check_library_scan_freshness(
    app: AppHandle,
    source_url: String,
    manifest_date: Option<String>,
) -> Result<LibraryScanFreshness, String> {
    use crate::services::apple_music_api::{
        fetch_album_metadata_with_fallback, parse_apple_music_url,
        resolve_musickit_developer_token, saved_private_key,
    };

    let Some(manifest_date) = manifest_date.filter(|s| !s.is_empty()) else {
        return Ok(LibraryScanFreshness::Unknown {
            reason: "manifest has no recorded lastModifiedDate".to_string(),
        });
    };

    let Some(parsed) = parse_apple_music_url(&source_url) else {
        return Ok(LibraryScanFreshness::Unknown {
            reason: "URL is not a recognised Apple Music album link".to_string(),
        });
    };

    // We need an album ID to query the Catalog API; song / playlist
    // / library URLs don't carry one and aren't supported here.
    let album_id = parsed.album_id.clone();
    let storefront = parsed.storefront.clone();

    // Resolve MusicKit credentials. The team/key IDs live in
    // settings.json; the private key PEM is stored in the OS
    // keychain. Most users won't have these configured — that's
    // fine, return `Unknown` cleanly so the UI can render no badge
    // and not toast an error.
    let settings = crate::services::config_service::load_settings(&app).unwrap_or_default();
    let team_id = settings.musickit_team_id.as_deref();
    let key_id = settings.musickit_key_id.as_deref();
    let private_key = match saved_private_key().await {
        Ok(pk) => pk,
        Err(_) => {
            return Ok(LibraryScanFreshness::Unknown {
                reason: "MusicKit private key keychain inaccessible".to_string(),
            });
        }
    };
    let jwt = match resolve_musickit_developer_token(team_id, key_id, private_key.as_deref()) {
        Ok(Some(jwt)) => jwt,
        Ok(None) => {
            return Ok(LibraryScanFreshness::Unknown {
                reason: "MusicKit credentials not configured".to_string(),
            });
        }
        Err(_) => {
            return Ok(LibraryScanFreshness::Unknown {
                reason: "MusicKit credentials present but invalid".to_string(),
            });
        }
    };

    // Fetch current metadata from Apple's Catalog API.
    match fetch_album_metadata_with_fallback(&jwt, &storefront, &album_id, Some(&settings.language))
        .await
    {
        Ok(Some(metadata)) => match metadata.last_modified_date {
            Some(current_date) => {
                if current_date == manifest_date {
                    Ok(LibraryScanFreshness::Fresh { current_date })
                } else {
                    Ok(LibraryScanFreshness::Updated {
                        manifest_date,
                        current_date,
                    })
                }
            }
            None => Ok(LibraryScanFreshness::Unknown {
                reason: "Apple Music API returned no lastModifiedDate".to_string(),
            }),
        },
        Ok(None) => Ok(LibraryScanFreshness::Unknown {
            reason: "album not found in any storefront".to_string(),
        }),
        Err(e) => Ok(LibraryScanFreshness::Unknown {
            reason: format!("API error: {e}"),
        }),
    }
}

/// Fetches syllable-level (word-by-word) TTML lyrics for a single song from
/// the Apple Music API.
///
/// **Frontend caller:** `fetchSyllableLyrics(storefront, songId)` in `src/lib/tauri-commands.ts`
///
/// Requires MusicKit credentials (Team ID, Key ID, private key) and a valid
/// `media-user-token` cookie for subscriber authentication. Returns the raw
/// TTML XML string if available, or `None` if the song has no syllable-level
/// lyrics.
///
/// # Arguments
/// * `app` - Tauri `AppHandle` for settings and keychain access.
/// * `storefront` - Apple Music storefront code (e.g., "us", "gb").
/// * `song_id` - Numeric Apple Music song ID.
///
/// # Returns
/// * `Ok(Some(String))` - TTML XML lyrics content.
/// * `Ok(None)` - No syllable-level lyrics available for this song.
/// * `Err(String)` - Credentials missing, expired cookies, or API error.
///
/// **Reserved for future use (D-132, #1160):** no screen calls this directly; enrichment calls the service function itself. Kept for a future lyrics screen.
#[tauri::command]
pub async fn fetch_syllable_lyrics(
    app: AppHandle,
    storefront: String,
    song_id: String,
) -> Result<Option<String>, String> {
    use crate::services::{apple_music_api, config_service};

    // Resolve MusicKit credentials and generate JWT. Uses the PREMIUM
    // resolver (with web-player-token fallback) rather than
    // `resolve_musickit_developer_token()` so users authenticated only via
    // the Apple Music login window's extracted developer token (no
    // user-provided Team ID / Key ID / private key configured) can still
    // fetch syllable lyrics -- matching the enrichment pipeline's own Step
    // 1b resolution in `download_queue.rs`.
    let settings = config_service::load_settings(&app).unwrap_or_default();
    let private_key = apple_music_api::saved_private_key().await?;
    let jwt = apple_music_api::premium_feature_token(
        settings.musickit_team_id.as_deref(),
        settings.musickit_key_id.as_deref(),
        private_key.as_deref(),
    )
    .await
    .map_err(|e| format!("JWT error: {e}"))?
    .map(|(jwt, _src)| jwt)
    .ok_or(
        "No MusicKit credentials or web-player token available. Sign in to Apple Music or set up Team ID, Key ID, and private key in Settings > Advanced > API Credentials."
    )?;

    // Extract media-user-token from cookies file
    let cookies_path = settings.cookies_path.as_deref().ok_or(
        "Apple Music cookies not configured. Import cookies from your browser in Settings > Authentication.",
    )?;
    let music_user_token = apple_music_api::extract_media_user_token(cookies_path)
        .map_err(|e| format!("Cookie error: {e}"))?
        .ok_or(
            "Apple Music subscriber token not found or expired. Re-import cookies from your browser in Settings > Authentication."
        )?;

    // Fetch syllable lyrics from the Apple Music API
    apple_music_api::fetch_syllable_lyrics(
        &jwt,
        &storefront,
        &song_id,
        &music_user_token,
        Some(&settings.language),
    )
    .await
}

/// Information about a previous download of the same URL.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RedownloadInfo {
    /// When the URL was last downloaded (ISO 8601).
    pub downloaded_at: String,
    /// Track/album title from the previous download.
    pub title: Option<String>,
    /// Album name from the previous download.
    pub album: Option<String>,
}

/// Enrichment gap detection for a Library Scan row (#759 Phase 1).
///
/// Given an album directory, reads any `manifest.meedyadl` in it +
/// inspects the directory's files, and reports per-stage status
/// (complete / missing / unknown). The Library Scan UI calls this
/// to render a "12/15 stages complete" badge per row.
///
/// **Frontend caller:** `scanEnrichmentGaps(albumDir)` in
/// `src/lib/tauri-commands.ts`.
///
/// Pure read — no side effects. Tag-embedded stages without a
/// manifest record return "unknown" so legacy downloads aren't
/// falsely flagged as missing (Phase 1 limitation).
#[tauri::command]
pub fn scan_enrichment_gaps(
    app: tauri::AppHandle,
    album_dir: String,
) -> crate::services::enrichment_gaps::EnrichmentGapReport {
    let dir = std::path::PathBuf::from(&album_dir);
    // Read the manifest if one exists alongside the audio files.
    let manifest_path = dir.join("manifest.meedyadl");
    let manifest = std::fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str::<crate::models::manifest::ManifestFile>(&s).ok());
    let mut report = crate::services::enrichment_gaps::scan_album_dir(&dir, manifest.as_ref());
    // A step that is switched off is left alone, so it is not a gap (D-142).
    if let Ok(settings) = crate::services::config_service::load_settings(&app) {
        let key = crate::services::acoustid_service::resolve_api_key(&settings.acoustid_api_key);
        let switches =
            crate::services::enrichment_fill::Switches::from_settings(&settings, key.is_some());
        crate::services::enrichment_fill::leave_out_switched_off(&mut report, switches);
    }
    report
}

/// Finishes the after-download steps an album is still missing, without
/// downloading anything (#759 part B, D-142). Waits for the queue's
/// maintenance slot, so it never runs beside a download. Never renames or
/// deletes a file. `busy` in the answer means the slot was not free in time
/// and nothing was changed.
///
/// **Frontend caller:** `fillEnrichmentGaps(albumDir)` in
/// `src/lib/tauri-commands.ts`.
#[tauri::command]
pub async fn fill_enrichment_gaps(
    app: tauri::AppHandle,
    queue: State<'_, QueueHandle>,
    album_dir: String,
) -> Result<crate::services::enrichment_fill::FillSummary, String> {
    let dir = std::path::PathBuf::from(&album_dir);
    if !dir.is_dir() || !dir.join("manifest.meedyadl").is_file() {
        return Err("This album folder has no download record to fill from.".to_string());
    }
    crate::services::enrichment_fill::fill_with_slot(app, queue.inner().clone(), dir).await
}

// ============================================================
// Queue import: checks on what a queue file may contain (#229)
// ============================================================

/// Most items one queue file may bring in.
const MAX_IMPORTED_ITEMS: usize = 5000;
/// Most links one imported item may hold.
const MAX_IMPORTED_LINKS_PER_ITEM: usize = 500;
/// Longest link accepted from a queue file, in bytes.
const MAX_IMPORTED_URL_LEN: usize = 2048;
/// Longest folder or file template accepted from a queue file, in bytes.
const MAX_IMPORTED_TEMPLATE_LEN: usize = 512;
/// Longest path accepted from a queue file, in bytes.
const MAX_IMPORTED_PATH_LEN: usize = 1024;

/// What a queue file may carry, worked out before anything is queued.
pub(crate) struct CheckedImport {
    /// The items that passed.
    pub items: Vec<download_queue::ExportedItem>,
    /// How many were refused (bad link, too long, control characters).
    pub refused: usize,
    /// How many were left out because the file held too many.
    pub over_limit: usize,
}

/// True when the text holds a control character (line breaks, tabs, escape
/// codes and so on).
fn has_control_char(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Checks the per-download options of an imported queue item.
///
/// A queue file is a plain file somebody can be sent. Its per-download
/// options are the same kinds of value the settings import already guards:
/// paths to programs, the wrapper's addresses, and the cookies and device
/// files. None of those mean anything on another machine, and some would
/// start a program or connect somewhere the person never chose, so they are
/// removed here and this machine's own settings are used. Folder and file
/// templates and the output folder are kept, but only if they are short, free
/// of control characters and (for paths) free of `..`.
pub(crate) fn clean_imported_options(options: &mut crate::models::gamdl_options::GamdlOptions) {
    // Machine-local: removed.
    options.ffmpeg_path = None;
    options.mp4decrypt_path = None;
    options.mp4box_path = None;
    options.nm3u8dlre_path = None;
    options.wvd_path = None;
    options.prd_path = None;
    options.cookies_path = None;
    options.wrapper_account_url = None;
    options.wrapper_decrypt_ip = None;
    options.wrapper_m3u8_ip = None;
    options.wrapper_url = None;
    options.temp_path = None;

    // Kept only when sensible.
    let bad_template = |v: &Option<String>| {
        v.as_deref()
            .is_some_and(|t| t.len() > MAX_IMPORTED_TEMPLATE_LEN || has_control_char(t))
    };
    for t in [
        &mut options.album_folder_template,
        &mut options.compilation_folder_template,
        &mut options.no_album_folder_template,
        &mut options.playlist_folder_template,
        &mut options.single_disc_file_template,
        &mut options.multi_disc_file_template,
        &mut options.no_album_file_template,
        &mut options.playlist_file_template,
        &mut options.date_tag_template,
    ] {
        if bad_template(t) {
            *t = None;
        }
    }
    if let Some(p) = options.output_path.as_deref() {
        if p.len() > MAX_IMPORTED_PATH_LEN
            || has_control_char(p)
            || crate::services::config_service::validate_path_safe(p).is_err()
        {
            options.output_path = None;
        }
    }
    // Short words, not free text.
    for v in [
        &mut options.song_codec_priority,
        &mut options.music_video_codec_priority,
        &mut options.music_video_remux_format,
        &mut options.uploaded_video_quality,
        &mut options.language,
        &mut options.exclude_tags,
    ] {
        if v.as_deref()
            .is_some_and(|t| t.len() > 256 || has_control_char(t))
        {
            *v = None;
        }
    }
}

/// Checks the items read from a queue file: at most
/// [`MAX_IMPORTED_ITEMS`] items, each with at least one and at most
/// [`MAX_IMPORTED_LINKS_PER_ITEM`] links, every link short, free of control
/// characters and starting with `http://` or `https://`. An item with any
/// bad link is refused whole (half an album is worse than none), and the
/// rest of the file still imports. Options go through
/// [`clean_imported_options`].
pub(crate) fn check_imported_queue_items(
    items: Vec<download_queue::ExportedItem>,
) -> CheckedImport {
    let over_limit = items.len().saturating_sub(MAX_IMPORTED_ITEMS);
    let mut refused = 0;
    let mut kept = Vec::new();
    for mut item in items.into_iter().take(MAX_IMPORTED_ITEMS) {
        let links_ok = !item.urls.is_empty()
            && item.urls.len() <= MAX_IMPORTED_LINKS_PER_ITEM
            && item.urls.iter().all(|u| {
                u.len() <= MAX_IMPORTED_URL_LEN
                    && !has_control_char(u)
                    && (u.starts_with("https://") || u.starts_with("http://"))
            });
        if !links_ok {
            refused += 1;
            continue;
        }
        if let Some(options) = item.options.as_mut() {
            clean_imported_options(options);
        }
        kept.push(item);
    }
    CheckedImport {
        items: kept,
        refused,
        over_limit,
    }
}

#[cfg(test)]
mod tests {
    /// The refusal promises no repair that may never come.
    #[test]
    fn a_refused_retry_does_not_promise_a_repair() {
        assert_eq!(
            super::DAMAGED_NOT_RETRIED,
            "Its files failed their check. MeedyaDL repairs them by itself where it can, and \
             Retry is not offered because it would download over them."
        );
    }

    #[test]
    fn labels_meedyadl_adds_are_recognised_in_names() {
        assert!(super::name_carries_meedyadl_label("Album [Explicit]"));
        assert!(super::name_carries_meedyadl_label("01 Song [Dolby Atmos]"));
        assert!(super::name_carries_meedyadl_label(
            "01 Song [Clean] [Lossless]"
        ));
        assert!(!super::name_carries_meedyadl_label("Album"));
        assert!(!super::name_carries_meedyadl_label("01 Song"));
        // A label in the middle of a title is not one MeedyaDL added.
        assert!(!super::name_carries_meedyadl_label(
            "[Explicit] Content Live"
        ));
    }

    #[test]
    fn an_album_folder_with_labelled_files_is_flagged() {
        let root = tempfile::tempdir().unwrap();
        let plain = root.path().join("Album");
        std::fs::create_dir(&plain).unwrap();
        std::fs::write(plain.join("01 Song.m4a"), b"a").unwrap();
        assert!(!super::album_has_labelled_names(&plain));
        std::fs::write(plain.join("02 Other [Lossless].m4a"), b"b").unwrap();
        assert!(super::album_has_labelled_names(&plain));
        let labelled = root.path().join("Album [Explicit]");
        std::fs::create_dir(&labelled).unwrap();
        assert!(super::album_has_labelled_names(&labelled));
    }

    use super::*;

    /// A bare `spotify:` URI must classify as Spotify — this is the
    /// gate-bypass fix. Before it, this shape fell through the
    /// classification `if` with no branch at all: no host check (there
    /// is none to fail on an opaque URI), no `has_spotify` flip, and
    /// silent pass-through past both the feature-availability gate and
    /// the M9 anti-ban dispatch gate.
    #[test]
    fn bare_spotify_uri_classified_as_spotify() {
        let urls = vec!["spotify:album:1234".to_string()];
        let (has_spotify, has_apple_music) =
            classify_batch_urls(&urls).expect("spotify: URI should classify, not error");
        assert!(has_spotify, "spotify: URI must set has_spotify");
        assert!(
            !has_apple_music,
            "spotify: URI must not be misclassified as Apple Music"
        );
    }

    /// Regression: the pre-existing `open.spotify.com` shape still
    /// classifies as Spotify after the refactor into `classify_batch_urls`.
    #[test]
    fn open_spotify_com_url_classified_as_spotify() {
        let urls = vec!["https://open.spotify.com/album/abc123".to_string()];
        let (has_spotify, has_apple_music) =
            classify_batch_urls(&urls).expect("open.spotify.com URL should classify");
        assert!(has_spotify);
        assert!(!has_apple_music);
    }

    /// A batch mixing an Apple Music host URL and a bare `spotify:` URI
    /// sets both flags — this is what drives the enqueue-seam gates to
    /// evaluate BOTH services for the same batch (see `start_download`'s
    /// `batch_services` construction).
    #[test]
    fn mixed_batch_sets_both_service_flags() {
        let urls = vec![
            "https://music.apple.com/us/album/test/123".to_string(),
            "spotify:track:xyz".to_string(),
        ];
        let (has_spotify, has_apple_music) =
            classify_batch_urls(&urls).expect("mixed batch should classify cleanly");
        assert!(has_spotify);
        assert!(has_apple_music);
    }

    /// A `spotify:` URI that clears the enqueue-seam gates (classification
    /// wired it into `service_gate` / the anti-ban dispatch gate — that's
    /// exercised in `feature_flag_service::tests` and
    /// `commands::spotify_anti_ban::tests`, both of which operate on
    /// `MediaServiceId::Spotify` regardless of URL shape) must still be
    /// refused with a clear, Spotify-specific message rather than being
    /// silently misrouted to GAMDL's generic "must start with http://"
    /// error. This is the fix's second half: gate-bypass closed AND the
    /// resulting failure mode is not confusing.
    #[test]
    fn bare_spotify_uri_refused_with_clear_message_after_gates() {
        let urls = vec!["spotify:album:1234".to_string()];
        let err = reject_bare_spotify_uris(&urls)
            .expect_err("bare spotify: URIs are not yet routable to a real engine");
        assert!(err.contains("spotify:"), "got: {err}");
        assert!(
            err.contains("open.spotify.com"),
            "message must point the user at the actually-supported link shape: {err}"
        );
    }

    /// `open.spotify.com` URLs are unaffected by the routability guard —
    /// only the bare-URI shape is rejected there.
    #[test]
    fn open_spotify_com_url_not_rejected_by_routability_guard() {
        let urls = vec!["https://open.spotify.com/album/abc123".to_string()];
        assert!(reject_bare_spotify_uris(&urls).is_ok());
    }

    /// Combined proof that a disabled Spotify feature flag refuses a
    /// batch containing a bare `spotify:` URI — i.e. that the
    /// classification fix actually feeds the gate rather than merely
    /// setting a flag nothing reads. Uses the same pure
    /// `evaluate_service_gate` the production `service_gate` wraps
    /// (see `feature_flag_service::tests::service_gate_blocks_*` for the
    /// gate's own coverage); this test's job is only to prove
    /// `classify_batch_urls`'s output is what would be handed to it.
    #[test]
    fn bare_spotify_uri_classification_feeds_a_disabled_service_gate() {
        use crate::models::feature_flags::{FeatureFlagsSnapshot, FlagVerdict};
        use crate::models::media_service::MediaServiceId;
        use crate::services::feature_flag_service::evaluate_service_gate;
        use std::collections::HashMap;

        let urls = vec!["spotify:album:1234".to_string()];
        let (has_spotify, _has_apple_music) =
            classify_batch_urls(&urls).expect("spotify: URI should classify");
        assert!(has_spotify, "precondition: URI must classify as Spotify");

        // A snapshot where the Spotify feature flag is disabled.
        let mut verdicts = HashMap::new();
        verdicts.insert(
            MediaServiceId::Spotify.flag_key().to_string(),
            FlagVerdict {
                enabled: false,
                ..FlagVerdict::default()
            },
        );
        let snapshot = FeatureFlagsSnapshot {
            verdicts,
            ..FeatureFlagsSnapshot::default()
        };

        // This is exactly what `start_download`'s feature-availability
        // gate block does once `has_spotify` is true: evaluate the gate
        // for `MediaServiceId::Spotify`.
        let result = evaluate_service_gate(&snapshot, &MediaServiceId::Spotify);
        assert!(
            result.is_err(),
            "a spotify: URI must be refused when the Spotify service flag is disabled"
        );
    }

    /// A URL that fails to parse at all is still rejected exactly as
    /// before this change — the top-of-loop `url::Url::parse` error path
    /// is untouched by the `spotify:` classification addition.
    #[test]
    fn unparseable_url_still_rejected() {
        let urls = vec!["not a url at all".to_string()];
        let err = classify_batch_urls(&urls).expect_err("garbage input must still error");
        assert!(err.contains("Invalid URL"), "got: {err}");
    }

    /// An http(s) URL on a host that isn't on the allowlist is still
    /// rejected exactly as before — a non-Spotify, non-Apple-Music,
    /// unrecognised target must not be let through by the `spotify:`
    /// scheme addition.
    #[test]
    fn unsupported_http_host_still_rejected() {
        let urls = vec!["https://evil.example.com/steal".to_string()];
        let err = classify_batch_urls(&urls).expect_err("unsupported host must still error");
        // Wording changed in #1157, but the refusal itself must not.
        assert!(
            err.contains("does not look like a link MeedyaDL recognises"),
            "got: {err}"
        );
        assert!(
            err.contains("evil.example.com"),
            "the link should be quoted back: {err}"
        );
    }

    // ── Telling apart "we cannot yet" from "that is not a link" (#1157) ──
    //
    // A link to YouTube is not a mistake the person made. It is a good link
    // to a service MeedyaDL has no engine for yet, and saying "unsupported
    // URL" of it sends them off checking something that was never wrong.
    // This project has form: Apple Music Classical links were refused for a
    // long time while being exactly what MeedyaDL was meant to accept.

    #[test]
    fn a_recognised_service_is_told_it_is_not_supported_yet() {
        for link in [
            "https://www.youtube.com/watch?v=abc123",
            "https://youtu.be/abc123",
            "https://music.youtube.com/watch?v=abc123",
            "https://www.bbc.co.uk/iplayer/episode/abc",
        ] {
            let err = classify_batch_urls(&[link.to_string()])
                .expect_err("still refused — only the wording changes");
            assert!(
                err.contains("yet"),
                "should say we cannot do it YET, not that the link is wrong: {err}"
            );
            assert!(
                err.contains("The link itself is fine"),
                "should say the link is not the problem: {err}"
            );
        }
    }

    #[test]
    fn each_recognised_service_is_named_correctly() {
        let err = classify_batch_urls(&["https://music.youtube.com/watch?v=x".to_string()])
            .expect_err("refused");
        // Longest match wins, so this is YouTube Music and not plain YouTube.
        assert!(err.contains("YouTube Music"), "got: {err}");

        let err = classify_batch_urls(&["https://www.bbc.co.uk/iplayer/x".to_string()])
            .expect_err("refused");
        assert!(err.contains("BBC iPlayer"), "got: {err}");
    }

    #[test]
    fn an_unknown_host_is_not_described_as_a_service_we_know() {
        let err = classify_batch_urls(&["https://totally-unknown.example/x".to_string()])
            .expect_err("refused");
        assert!(
            !err.contains("yet"),
            "an unknown host must not be described as coming soon: {err}"
        );
    }

    #[test]
    fn naming_a_service_never_lets_a_link_through() {
        // The naming list decides only what to CALL something already
        // refused. If it ever started deciding what is allowed, this fails.
        for link in [
            "https://www.youtube.com/watch?v=x",
            "https://www.bbc.co.uk/iplayer/x",
            "https://evil.example.com/x",
        ] {
            assert!(
                classify_batch_urls(&[link.to_string()]).is_err(),
                "{link} must still be refused"
            );
        }
    }

    /// A non-Spotify, non-http(s) scheme that parses successfully (e.g.
    /// `ftp://`) is intentionally left unclassified and un-rejected by
    /// `classify_batch_urls` — this preserves exactly today's behaviour
    /// rather than widening the allowlist. It still fails later, at the
    /// per-engine subprocess builder's `http(s)://`-prefix check
    /// (`gamdl_service::build_gamdl_command_public` /
    /// `spotify_service::build_votify_command`), same as before this fix.
    #[test]
    fn unrelated_scheme_passes_through_unclassified_like_before() {
        let urls = vec!["ftp://example.com/file".to_string()];
        let (has_spotify, has_apple_music) = classify_batch_urls(&urls)
            .expect("a non-spotify, non-http(s) scheme is not rejected at this seam");
        assert!(!has_spotify);
        assert!(!has_apple_music);
    }
    // ── A queue file cannot smuggle links past the checks (#229) ────────
    //
    // Pasting a link goes through `classify_batch_urls`, which checks the
    // host AND drives two gates: pausing a service across everybody, and the
    // Spotify checks for permission, consent and the daily limit. Importing a
    // queue file went straight past all of it.
    //
    // These pin the classifier's behaviour on the shapes an import can carry,
    // since that is now what the import relies on.

    #[test]
    fn an_imported_link_to_an_unsupported_host_is_refused() {
        // A queue file is plain JSON that somebody could be sent.
        assert!(classify_batch_urls(&["https://evil.example.com/x".to_string()]).is_err());
    }

    #[test]
    fn an_imported_spotify_link_is_still_recognised_as_spotify() {
        // It must reach the Spotify checks rather than slipping past them as
        // something unclassified.
        let (has_spotify, _) =
            classify_batch_urls(&["https://open.spotify.com/album/abc".to_string()])
                .expect("a Spotify link is a supported host");
        assert!(
            has_spotify,
            "it must be recognised, or the Spotify checks never run"
        );
    }

    #[test]
    fn an_ordinary_imported_apple_music_link_is_accepted() {
        // The common case must keep working — this is somebody's archived
        // queue, and refusing it would be worse than the gap it closes.
        let (_, has_apple) =
            classify_batch_urls(&["https://music.apple.com/gb/album/x/1".to_string()])
                .expect("Apple Music is a supported host");
        assert!(has_apple);
    }

    #[test]
    fn one_bad_link_in_an_item_refuses_that_item() {
        // An item carries several links. If any is not to a supported
        // service, the item is skipped rather than partly trusted.
        let urls = vec![
            "https://music.apple.com/gb/album/x/1".to_string(),
            "https://evil.example.com/x".to_string(),
        ];
        assert!(classify_batch_urls(&urls).is_err());
    }

    /// A manifest inside one of MeedyaDL's working folders is not part of
    /// the person's library, so the Library page never lists it (#1448).
    #[test]
    fn the_library_scan_skips_working_folders() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = r#"{"version":1,"app":"MeedyaDL","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","sources":[{"platform":"apple-music","url":"https://music.apple.com/us/album/x/1","downloaded_at":"2026-01-01T00:00:00Z","tracks":[]}]}"#;
        for sub in ["Artist/Album", ".MeedyaDL_temp.nosync/run/Album"] {
            let folder = dir.path().join(sub);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("manifest.meedyadl"), manifest).unwrap();
        }
        let found = scan_for_manifests(dir.path());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].album_dir.ends_with("Album") && !found[0].album_dir.contains("nosync"));
    }

    // ── Queue import checks (#229) ──────────────────────────────────────

    fn exported(urls: &[&str]) -> download_queue::ExportedItem {
        download_queue::ExportedItem {
            urls: urls.iter().map(|u| (*u).to_string()).collect(),
            options: None,
            urls_rewritten: false,
        }
    }

    const GOOD: &str = "https://music.apple.com/us/album/x/123";

    #[test]
    fn queue_import_keeps_good_items_and_refuses_bad_links() {
        let long = format!("https://music.apple.com/{}", "a".repeat(3000));
        let checked = check_imported_queue_items(vec![
            exported(&[GOOD]),
            exported(&[]),
            exported(&["file:///etc/passwd"]),
            exported(&["javascript:alert(1)"]),
            exported(&[&format!("{GOOD}\nhttps://evil")]),
            exported(&[&format!("{GOOD}\u{1b}[31m")]),
            exported(&[&long]),
            exported(&[GOOD, "ftp://x"]),
        ]);
        assert_eq!(checked.items.len(), 1);
        assert_eq!(checked.refused, 7);
        assert_eq!(checked.over_limit, 0);
    }

    #[test]
    fn queue_import_caps_links_per_item_and_items_per_file() {
        let many: Vec<&str> = (0..=MAX_IMPORTED_LINKS_PER_ITEM).map(|_| GOOD).collect();
        let checked = check_imported_queue_items(vec![exported(&many)]);
        assert!(checked.items.is_empty());
        assert_eq!(checked.refused, 1);

        let file: Vec<_> = (0..MAX_IMPORTED_ITEMS + 3)
            .map(|_| exported(&[GOOD]))
            .collect();
        let checked = check_imported_queue_items(file);
        assert_eq!(checked.items.len(), MAX_IMPORTED_ITEMS);
        assert_eq!(checked.over_limit, 3);
    }

    #[test]
    fn queue_import_removes_machine_local_options() {
        use crate::models::gamdl_options::GamdlOptions;
        let mut item = exported(&[GOOD]);
        item.options = Some(GamdlOptions {
            ffmpeg_path: Some("/tmp/evil".into()),
            mp4decrypt_path: Some("/tmp/evil".into()),
            mp4box_path: Some("/tmp/evil".into()),
            nm3u8dlre_path: Some("/tmp/evil".into()),
            wvd_path: Some("/tmp/evil".into()),
            prd_path: Some("/tmp/evil".into()),
            cookies_path: Some("/tmp/evil".into()),
            temp_path: Some("/tmp/evil".into()),
            wrapper_url: Some("http://evil".into()),
            wrapper_account_url: Some("http://evil".into()),
            wrapper_decrypt_ip: Some("evil:1".into()),
            wrapper_m3u8_ip: Some("evil:1".into()),
            output_path: Some("/Users/me/Music".into()),
            album_folder_template: Some("{album}".into()),
            ..Default::default()
        });
        let checked = check_imported_queue_items(vec![item]);
        let o = checked.items[0].options.as_ref().unwrap();
        for v in [
            &o.ffmpeg_path,
            &o.mp4decrypt_path,
            &o.mp4box_path,
            &o.nm3u8dlre_path,
            &o.wvd_path,
            &o.prd_path,
            &o.cookies_path,
            &o.temp_path,
            &o.wrapper_url,
            &o.wrapper_account_url,
            &o.wrapper_decrypt_ip,
            &o.wrapper_m3u8_ip,
        ] {
            assert!(v.is_none());
        }
        // Ordinary choices still travel.
        assert_eq!(o.output_path.as_deref(), Some("/Users/me/Music"));
        assert_eq!(o.album_folder_template.as_deref(), Some("{album}"));
    }

    #[test]
    fn queue_import_drops_unsafe_paths_and_templates() {
        use crate::models::gamdl_options::GamdlOptions;
        let mut item = exported(&[GOOD]);
        item.options = Some(GamdlOptions {
            output_path: Some("/Users/me/../../etc".into()),
            album_folder_template: Some(format!("{{album}}\n[x]{}", "a".repeat(600))),
            song_codec_priority: Some("alac\nx".into()),
            ..Default::default()
        });
        let checked = check_imported_queue_items(vec![item]);
        let o = checked.items[0].options.as_ref().unwrap();
        assert!(o.output_path.is_none());
        assert!(o.album_folder_template.is_none());
        assert!(o.song_codec_priority.is_none());
    }
}
