// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Pre-flight health check service.
// =================================
//
// Provides reusable health check functions that run before queue processing
// begins. These checks warn the user about potential issues (no internet,
// expired cookies, wrapper service down) without blocking the download queue.
//
// ## Architecture
//
// This service extracts validation logic that was previously inline in
// `commands/settings.rs` into reusable functions. Both the pre-flight
// checks in `download_queue.rs` and the existing Tauri commands use
// these shared functions.
//
// ## Checks
//
// 1. **Internet connectivity** — two-tier probe: provider-neutral Tier 1
//    (Cloudflare / Google), then a Tier 2 probe against the API of the
//    detected download service (Apple Music by default, Spotify when the
//    queued URL(s) resolve to `MediaServiceId::Spotify` — see A1)
// 2. **Cookie validation** — Netscape format parsing, expiry check, Apple domain check
// 3. **Wrapper health** — HTTP GET to the wrapper service URL (5s timeout)
//
// ## Design
//
// Each check function returns `Option<PreflightWarning>`:
// - `None` = check passed, no issues found
// - `Some(warning)` = issue detected, warning should be shown to the user
//
// Warnings are non-blocking — the download queue proceeds regardless.
// The frontend displays them as persistent yellow toasts.

use serde::Serialize;

use crate::commands::settings::CookieValidation;
use crate::services::gamdl_capabilities::WrapperRequirement;

// ============================================================
// Types
// ============================================================

/// Identifies which pre-flight check produced a warning.
///
/// Serialized as snake_case strings for the frontend TypeScript types.
/// Used in the `"preflight-warning"` Tauri event payload.
///
/// Mirrors: `PreflightCheck` in `src/types/index.ts`
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightCheck {
    /// Internet connectivity check (HTTP GET to apple.com)
    Internet,
    /// Cookie file validation (format, expiry, Apple domains)
    Cookies,
    /// Wrapper service health check (HTTP GET to wrapper URL)
    Wrapper,
    /// Wrapper m3u8 socket reachability (TCP connect to `wrapper_m3u8_ip`),
    /// required by GAMDL v3.1+ when `--use-wrapper` is set.
    WrapperM3u8,
    /// Wrapper decryption socket reachability (TCP connect to
    /// `wrapper_decrypt_ip`), required by GAMDL whenever
    /// `--use-wrapper` is set. Catches the common remote-wrapper
    /// misconfiguration where the user has set the account URL +
    /// m3u8 IP to a LAN host but left decrypt at the loopback
    /// default — see #743.
    WrapperDecrypt,
    /// Wrapper-v2 daemon health check (#853) — HTTP `GET /health`
    /// on the configured `wrapper_url`. Replaces the three v1 socket
    /// preflights above on GAMDL ≥ 3.6. Surfaces as a yellow toast
    /// when the wrapper-v2 container isn't running, isn't bound to
    /// the configured URL, or returns a non-200 status.
    WrapperV2Health,
    /// Wrapper-v2 daemon login state (#853) — HTTP `GET /me` to
    /// determine whether the wrapper has an active Apple Music
    /// session, plus an automatic `POST /login` retry when
    /// credentials are present. Required because GAMDL ≥ 3.6 would
    /// otherwise interactively prompt for credentials on stdin
    /// (which MeedyaDL cannot answer from a subprocess context),
    /// silently hanging the download. Surfaces as a yellow toast
    /// when the wrapper is reachable but logged out and no
    /// credentials are available.
    WrapperV2Auth,
    /// Output directory writability check (filesystem probe)
    OutputPath,
}

/// Payload emitted to the frontend via the `"preflight-warning"` Tauri event.
///
/// Each warning represents a single pre-flight check that detected an issue.
/// The frontend displays these as persistent yellow toast notifications.
///
/// Mirrors: `PreflightWarning` in `src/types/index.ts`
#[derive(Debug, Clone, Serialize)]
pub struct PreflightWarning {
    /// Which health check produced this warning
    pub check: PreflightCheck,
    /// Human-readable warning message for the user
    pub message: String,
}

// ============================================================
// Internet Connectivity Check
// ============================================================

/// Checks internet connectivity using a multi-provider, multi-tier approach.
///
/// ## Strategy
///
/// The check runs in two tiers to differentiate three scenarios:
///
/// **Tier 1 — General internet connectivity** (provider-neutral):
/// Tests Cloudflare (`1.1.1.1`) and Google (`google.com`) in sequence.
/// These are among the most reliable endpoints on the internet and are
/// independent of Apple's infrastructure. If either responds, the internet
/// is working. This avoids false "no internet" warnings when Apple alone
/// is experiencing an outage (which has happened with global CDN failures).
///
/// **Tier 2 — Service API reachability** (service-specific):
/// Only runs if Tier 1 passes. Tests the actual API endpoint the detected
/// download service connects to (see [`tier2_probe_endpoint`]). Even a 401
/// Unauthorized response counts as "reachable" (proves TCP/TLS works to
/// that service's servers).
///
/// ## Outcomes
///
/// | Tier 1 | Tier 2 | Result |
/// |--------|--------|--------|
/// | Pass   | Pass   | No warning |
/// | Pass   | Fail   | "<Service> is unreachable (internet is working)" |
/// | Fail   | —      | "No internet connectivity" (Tier 2 skipped) |
///
/// ## Performance
///
/// Happy path (everything works): two sequential HTTP GETs (~10ms each).
/// Cloudflare is tested first because it's the fastest global anycast network.
/// Each request has a 5-second timeout. Worst case (all fail): ~15 seconds
/// (3 endpoints × 5s timeout), but this only happens when offline.
///
/// ## Service-aware Tier 2 (A1)
///
/// `service` identifies which download service the queued URL(s) target —
/// resolved by the caller (typically via
/// [`crate::models::media_service::MediaServiceId::from_url`] against the
/// first URL about to be queued). `None` — no URLs yet, an unrecognised
/// URL, or a service without a dedicated probe (`YouTube`, `YouTube Music`,
/// `BBC iPlayer` — planned milestones, no endpoint wired yet) — falls back
/// to the original Apple Music probe, preserving this function's
/// pre-existing behaviour byte-for-byte for every caller that doesn't pass
/// a service (or passes `Some(MediaServiceId::AppleMusic)`).
///
/// # Returns
/// - `None` if the service's API is reachable
/// - `Some(PreflightWarning)` with a message differentiating the failure mode
pub async fn check_internet_connectivity(
    service: Option<crate::models::media_service::MediaServiceId>,
) -> Option<PreflightWarning> {
    let client = crate::utils::http_client::build_simple(5).ok()?;

    // === Tier 1: General internet connectivity ===
    // Test provider-neutral endpoints. If any responds, internet is working.
    // Order: Cloudflare (fastest anycast) → Google (most reliable fallback).
    // Each endpoint's result is logged individually for diagnostics.
    log::info!("Pre-flight internet check: starting Tier 1 (general connectivity)");

    let cloudflare_result = try_reach(&client, "Cloudflare", "https://1.1.1.1/").await;
    let has_internet = if cloudflare_result {
        // Cloudflare passed — skip Google (short-circuit)
        log::info!("Pre-flight internet check: Google (google.com) → skipped (Cloudflare passed)");
        true
    } else {
        // Cloudflare failed — try Google as fallback
        try_reach(&client, "Google", "https://www.google.com/").await
    };

    let (tier2_name, tier2_url) = tier2_probe_endpoint(service);

    if !has_internet {
        log::warn!("Pre-flight internet check: Tier 1 FAILED — no general internet connectivity");
        log::info!("Pre-flight internet check: Tier 2 ({tier2_name}) → skipped (no internet)");
        return Some(PreflightWarning {
            check: PreflightCheck::Internet,
            message: "No internet connectivity — could not reach Cloudflare or Google. \
                      Check your network connection."
                .to_string(),
        });
    }

    log::info!("Pre-flight internet check: Tier 1 PASSED — general internet is working");

    // === Tier 2: service API reachability ===
    // Internet works, but can we reach the specific API endpoint the
    // detected service connects to? Any HTTP response (including 401, 403)
    // counts as reachable.
    log::info!("Pre-flight internet check: starting Tier 2 ({tier2_name})");
    if try_reach(&client, tier2_name, tier2_url).await {
        log::info!("Pre-flight internet check: all tiers PASSED");
        return None; // Everything is reachable
    }

    // Internet works but the service's API doesn't — service-specific issue.
    // Each branch's message string is the pre-existing, hand-authored
    // wording — kept as literal `match` arms (not a `format!` template)
    // so the Apple Music case stays byte-identical to the pre-A1 message
    // and Spotify gets its own naturally-worded message rather than a
    // generic "<Service> is unreachable" mad-lib.
    log::warn!(
        "Pre-flight internet check: Tier 2 FAILED — {tier2_name} unreachable (internet is working)"
    );
    let message = match service {
        Some(crate::models::media_service::MediaServiceId::Spotify) => {
            "Spotify API is unreachable (internet is working) — \
             Spotify's servers may be temporarily unavailable or blocked by your network"
                .to_string()
        }
        _ => "Apple Music API is unreachable (internet is working) — \
              Apple's servers may be temporarily unavailable or blocked by your network"
            .to_string(),
    };
    Some(PreflightWarning {
        check: PreflightCheck::Internet,
        message,
    })
}

/// Resolves the Tier 2 probe (display name, URL) for a detected download
/// service.
///
/// `Some(MediaServiceId::AppleMusic)` and `None` intentionally produce the
/// exact same `("Apple Music API", "https://amp-api.music.apple.com/")`
/// pair this module used before A1 — combined with the literal message
/// arms in [`check_internet_connectivity`], this keeps that case
/// byte-identical to the pre-A1 hardcoded behaviour.
///
/// Services without a dedicated probe yet (`YouTubeMusic`, `YouTube`,
/// `BBCiPlayer` — all planned milestones with no shipped engine to probe)
/// fall back to the Apple Music endpoint too, matching the pre-A1 default
/// rather than guessing at an endpoint that doesn't exist yet.
fn tier2_probe_endpoint(
    service: Option<crate::models::media_service::MediaServiceId>,
) -> (&'static str, &'static str) {
    use crate::models::media_service::MediaServiceId;
    match service {
        Some(MediaServiceId::Spotify) => ("Spotify API", "https://api.spotify.com/"),
        _ => ("Apple Music API", "https://amp-api.music.apple.com/"),
    }
}

/// Attempts a single HTTP GET and returns `true` if any response was received.
///
/// Any HTTP status (200, 401, 403, 5xx) counts as "reachable" — we only care
/// about network-level connectivity (DNS, TCP, TLS), not HTTP-level success.
/// Logs the result with the endpoint name, HTTP status, and response time.
async fn try_reach(client: &reqwest::Client, name: &str, url: &str) -> bool {
    let start = std::time::Instant::now();
    match client.get(url).send().await {
        Ok(response) => {
            let elapsed = start.elapsed();
            log::info!(
                "Pre-flight internet check: {} ({}) → reachable ({}, {:.0?})",
                name,
                url,
                response.status(),
                elapsed,
            );
            true
        }
        Err(e) => {
            let elapsed = start.elapsed();
            // Categorise the failure for clearer diagnostics
            let reason = if e.is_timeout() {
                "timeout".to_string()
            } else if e.is_connect() {
                "connection refused".to_string()
            } else {
                format!("{e}")
            };
            log::info!(
                "Pre-flight internet check: {} ({}) → unreachable ({}, {:.0?})",
                name,
                url,
                reason,
                elapsed,
            );
            false
        }
    }
}

// ============================================================
// Cookie Validation
// ============================================================

/// Parses a Netscape-format cookies file and returns detailed validation.
///
/// This is the shared implementation used by both:
/// - `commands::settings::validate_cookies_file` (frontend cookie picker)
/// - `validate_cookies` below (pre-flight check)
///
/// # Netscape Cookie Format
/// Each cookie line is tab-separated with 7 fields:
/// `domain \t subdomains \t path \t secure \t expiry \t name \t value`
/// Lines starting with `#` are comments. Empty lines are skipped.
/// See: <https://curl.se/docs/http-cookies.html>
///
/// # Arguments
/// * `path` - Absolute path to the Netscape-format cookies file
///
/// # Returns
/// * `Ok(CookieValidation)` - Detailed validation result with counts and warnings
/// * `Err(String)` - File read error (not found, permission denied, etc.)
pub fn parse_cookies_file(path: &str) -> Result<CookieValidation, String> {
    // Read the entire cookie file into memory.
    // Cookie files are typically small (< 100KB) so reading all at once is fine.
    let contents =
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read cookie file: {e}"))?;

    // Tracking variables for the validation scan
    let mut cookie_count = 0;
    let mut domains = std::collections::HashSet::new();
    let mut apple_music_cookies = 0;
    let mut expired = false;
    let mut warnings = Vec::new();
    // Current UTC timestamp for comparing against cookie expiry times
    let now = crate::utils::time_compat::now_utc().unix_timestamp();

    // Parse each line of the Netscape cookie file
    for line in contents.lines() {
        // Skip comments (lines starting with #) and empty lines.
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Split the line by tabs into the 7 expected fields.
        // Fields[0] = domain (may have leading dot for subdomain matching)
        // Fields[4] = expiry (Unix timestamp, 0 means session cookie)
        let fields: Vec<&str> = trimmed.split('\t').collect();
        if fields.len() >= 7 {
            cookie_count += 1;
            // Strip the leading dot from domain for consistent deduplication
            let domain = fields[0].trim_start_matches('.');
            domains.insert(domain.to_string());

            // Check for Apple Music related domains
            if domain.contains("apple.com") || domain.contains("mzstatic.com") {
                apple_music_cookies += 1;

                // Parse the expiry timestamp to check validity
                if let Ok(expiry) = fields[4].parse::<i64>() {
                    if expiry > 0 && expiry < now {
                        expired = true;
                    } else if expiry > 0 {
                        let days_until_expiry = (expiry - now) / 86400;
                        if days_until_expiry < 7 {
                            warnings.push(format!(
                                "Apple Music cookies expire in {days_until_expiry} day(s)"
                            ));
                        }
                    }
                }
            }
        }
    }

    let valid = cookie_count > 0;

    if apple_music_cookies == 0 {
        warnings.push("No Apple Music cookies found in file".to_string());
    }

    if expired {
        warnings.push(
            "Some Apple Music cookies have expired - you may need to re-export them".to_string(),
        );
    }

    Ok(CookieValidation {
        valid,
        cookie_count,
        domains: domains.into_iter().collect(),
        apple_music_cookies,
        expired,
        warnings,
    })
}

/// Validates a cookies file and returns a pre-flight warning if issues are found.
///
/// Wraps `parse_cookies_file()` and converts the detailed `CookieValidation`
/// into a simple `PreflightWarning` for the toast notification system.
///
/// # Arguments
/// * `cookies_path` - Absolute path to the Netscape-format cookies file
///
/// # Returns
/// - `None` if cookies are valid and contain non-expired Apple Music entries
/// - `Some(PreflightWarning)` if any issue is detected
pub fn validate_cookies(cookies_path: &str) -> Option<PreflightWarning> {
    match parse_cookies_file(cookies_path) {
        Ok(validation) => {
            if !validation.valid {
                Some(PreflightWarning {
                    check: PreflightCheck::Cookies,
                    message: "Cookies file is invalid or empty".to_string(),
                })
            } else if validation.apple_music_cookies == 0 {
                Some(PreflightWarning {
                    check: PreflightCheck::Cookies,
                    message: "No Apple Music cookies found in cookies file".to_string(),
                })
            } else if validation.expired {
                Some(PreflightWarning {
                    check: PreflightCheck::Cookies,
                    message: "Apple Music cookies have expired — re-export from your browser"
                        .to_string(),
                })
            } else {
                None
            }
        }
        Err(e) => Some(PreflightWarning {
            check: PreflightCheck::Cookies,
            message: format!("Cannot read cookies file: {e}"),
        }),
    }
}

// ============================================================
// Wrapper Health Check
// ============================================================

/// Turns an error from the web library into words that are safe to show
/// on screen and to write into the logs.
///
/// **Why this exists.** A wrapper address can carry a sign-in token,
/// either in its query string (`?token=…`) or as a name and password in
/// front of the host (`http://name:password@host`). The web library adds
/// the full address to the end of its own error text ("… for url
/// (http://…)"), so printing its error as it stands writes the token into
/// the activity log file on disk, the daily log file and a toast. That is
/// the leak finding 3 of #1215 was about, and the wrapper-v2 messages
/// below still did it after the wrapper-v1 one had been fixed.
///
/// Two steps, each covering the other:
///
/// 1. `without_url()` removes the address the library attached. With the
///    version of the library in use today, that is the only address in
///    its error text.
/// 2. What is left then goes through the same cleaner the crash reports
///    use (`redact_urls_in_text`), which drops the query string and any
///    name and password from anything that still looks like a web
///    address. That is for a later version of the library that prints
///    more — nobody upgrading it would think to come back here.
///
/// **What this cannot do.** It only cleans the library's error. Every
/// message that also names the wrapper's address must clean that itself,
/// with `redact_url_query`, as the checks below do. And that one finds a
/// name and password only after a `http://`-style start: an address
/// typed without one, such as `name:password@127.0.0.1`, cannot be
/// connected to, but would still be printed with the password in it.
pub(crate) fn http_error_for_message(err: reqwest::Error) -> String {
    crate::services::crash_report_service::redact_urls_in_text(&err.without_url().to_string())
}

/// Pings the wrapper service URL with an HTTP GET and 5-second timeout.
///
/// Any HTTP response (even 404 or 500) counts as "reachable" — the wrapper
/// is running but may need configuration. Only network-level failures
/// (timeout, connection refused, DNS failure) produce a warning.
///
/// # Arguments
/// * `wrapper_url` - The wrapper service URL (e.g., `http://127.0.0.1:30020`)
///
/// # Returns
/// - `None` if the wrapper responded (any HTTP status)
/// - `Some(PreflightWarning)` if the wrapper is unreachable
pub async fn check_wrapper_health(wrapper_url: &str) -> Option<PreflightWarning> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;

    match client.get(wrapper_url).send().await {
        Ok(_) => None,
        Err(e) => {
            // Security: the wrapper's address can carry a sign-in token in
            // its query string — that is exactly what `redact_url_query`
            // exists for elsewhere in the app. This message goes into the
            // daily log file, the on-disk activity log, AND a toast, so
            // the raw address must never appear in it. We also clean the
            // error itself (`http_error_for_message`), because reqwest's
            // own error text appends "for url (...)" whenever it knows
            // the address it was trying to reach.
            let safe_url = crate::services::download_queue::redact_url_query(wrapper_url);
            let message = if e.is_timeout() {
                format!("Wrapper service at {safe_url} timed out — check that it is running")
            } else if e.is_connect() {
                format!("Cannot connect to wrapper at {safe_url} — is the service running?")
            } else {
                format!("Wrapper health check failed: {}", http_error_for_message(e))
            };
            Some(PreflightWarning {
                check: PreflightCheck::Wrapper,
                message,
            })
        }
    }
}

/// Probes the wrapper's decryption service via a 3-second TCP connect
/// (#743). Mirrors `check_wrapper_m3u8_health` exactly — same host:port
/// shape, same 3-second timeout, same warning surface — only the
/// failure message differs.
///
/// **Why this matters:** GAMDL opens an outbound TCP connection to the
/// configured `wrapper_decrypt_ip` (default `"127.0.0.1:10020"`) for
/// every encrypted sample it needs to decrypt. Cookie-mode downloads
/// never hit this socket; wrapper-mode downloads always do. If the
/// user has set `wrapper_account_url` + `wrapper_m3u8_ip` to a LAN
/// host but left `wrapper_decrypt_ip` at the loopback default — the
/// classic "I followed the wrapper docs but ALAC downloads still
/// fail" symptom — this preflight surfaces the mistake at queue time
/// instead of mid-download.
///
/// Returns:
/// - `None` if the socket accepts the connection.
/// - `Some(PreflightWarning)` on parse error, connect refusal, or timeout.
pub async fn check_wrapper_decrypt_health(wrapper_decrypt_ip: &str) -> Option<PreflightWarning> {
    let (host, port_str) = match crate::utils::wrapper_address::split_decrypt_address(
        wrapper_decrypt_ip,
    ) {
        Some((h, p)) => (h, p),
        None => {
            return Some(PreflightWarning {
                check: PreflightCheck::WrapperDecrypt,
                message: format!(
                    "Wrapper decryption address '{wrapper_decrypt_ip}' is malformed — expected host:port (e.g. 127.0.0.1:10020)"
                ),
            });
        }
    };
    let port: u16 = match port_str.parse() {
        Ok(p) => p,
        Err(_) => {
            return Some(PreflightWarning {
                check: PreflightCheck::WrapperDecrypt,
                message: format!(
                    "Wrapper decryption port '{port_str}' in '{wrapper_decrypt_ip}' is not a valid number"
                ),
            });
        }
    };

    let connect = tokio::net::TcpStream::connect((host.as_str(), port));
    match tokio::time::timeout(std::time::Duration::from_secs(3), connect).await {
        Ok(Ok(_stream)) => None,
        Ok(Err(err)) => Some(PreflightWarning {
            check: PreflightCheck::WrapperDecrypt,
            message: format!(
                "Wrapper decryption socket at {wrapper_decrypt_ip} is unreachable — \
                 GAMDL needs your wrapper to expose its decryption service here ({err})"
            ),
        }),
        Err(_) => Some(PreflightWarning {
            check: PreflightCheck::WrapperDecrypt,
            message: format!(
                "Wrapper decryption socket at {wrapper_decrypt_ip} timed out — \
                 check that your wrapper's decryption service is running"
            ),
        }),
    }
}

/// Probes the wrapper's m3u8 service (GAMDL v3.1+) via a 3-second TCP
/// connect.
///
/// Format: `"host:port"` (e.g. `"127.0.0.1:20020"`). The split is strict —
/// the wrapper m3u8 protocol opens a raw TCP socket, so there is no URL
/// parsing to do.
///
/// Returns:
/// - `None` if the socket accepts the connection.
/// - `Some(PreflightWarning)` on parse error, connect refusal, or timeout.
pub async fn check_wrapper_m3u8_health(wrapper_m3u8_ip: &str) -> Option<PreflightWarning> {
    // Parse `host:port`. Reject empty, missing colon, or un-parseable port.
    let (host, port_str) = match wrapper_m3u8_ip.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && !p.is_empty() => (h, p),
        _ => {
            return Some(PreflightWarning {
                check: PreflightCheck::WrapperM3u8,
                message: format!(
                    "Wrapper m3u8 address '{wrapper_m3u8_ip}' is malformed — expected host:port (e.g. 127.0.0.1:20020)"
                ),
            });
        }
    };
    let port: u16 = match port_str.parse() {
        Ok(p) => p,
        Err(_) => {
            return Some(PreflightWarning {
                check: PreflightCheck::WrapperM3u8,
                message: format!(
                    "Wrapper m3u8 port '{port_str}' in '{wrapper_m3u8_ip}' is not a valid number"
                ),
            });
        }
    };

    let connect = tokio::net::TcpStream::connect((host, port));
    match tokio::time::timeout(std::time::Duration::from_secs(3), connect).await {
        Ok(Ok(_stream)) => None,
        Ok(Err(err)) => Some(PreflightWarning {
            check: PreflightCheck::WrapperM3u8,
            message: format!(
                "Wrapper m3u8 socket at {wrapper_m3u8_ip} is unreachable — GAMDL 3.1+ needs your wrapper to expose an m3u8 service here ({err})"
            ),
        }),
        Err(_) => Some(PreflightWarning {
            check: PreflightCheck::WrapperM3u8,
            message: format!(
                "Wrapper m3u8 socket at {wrapper_m3u8_ip} timed out — check that your wrapper's m3u8 service is running"
            ),
        }),
    }
}

// ============================================================
// Wrapper-v2 Health Check (#853, GAMDL ≥ 3.6)
// ============================================================

/// Wrapper-v2 daemon `/me` payload subset used by MeedyaDL.
///
/// Matches the shape returned by [wrapper-v2](https://github.com/glomatico/wrapper-v2):
///
/// ```json
/// {
///   "version": "0.0.2",
///   "runtime": { "playback_ready": true },
///   "auth":    { "state": "logged_out" | "in_progress" | "awaiting_2fa" | "authenticated" | "failed" }
/// }
/// ```
///
/// We deserialise the fields we act on (`auth.state` for the login gate
/// and `runtime.playback_ready` for the FairPlay-ready signal) plus the
/// daemon `version` (captured for diagnostics). Everything else is dropped.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct WrapperV2Me {
    pub auth: WrapperV2AuthBlock,
    #[serde(default)]
    pub runtime: WrapperV2RuntimeBlock,
    /// Wrapper-v2 daemon version string (e.g. `"0.0.2"`), if reported.
    /// GAMDL 3.8.2 hard-requires `0.0.2` — an exact-match check on this
    /// field at CLI startup, aborting the process on any mismatch.
    /// [`check_wrapper_v2_auth`] enforces a preflight warning ahead of
    /// that failure once the detected GAMDL release is 3.8.2 to 4.0.x
    /// (`GamdlFeature::WrapperDecryptHostPort`).
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct WrapperV2AuthBlock {
    /// One of exactly five daemon states (verified against wrapper-v2
    /// `src/daemon/apple/auth.cpp`): `"logged_out"`, `"in_progress"`,
    /// `"awaiting_2fa"`, `"authenticated"`, `"failed"`. MeedyaDL currently
    /// only gates on `== "authenticated"`; any future `match` must use the
    /// full set (the earlier comment's `"logging_in"` was never a real
    /// daemon value).
    pub state: String,
}

#[derive(Debug, Clone, serde::Deserialize, Default)]
pub struct WrapperV2RuntimeBlock {
    /// True when FairPlay decrypt is available — required for the
    /// non-`aac-web` codec families. `aac-web` works without this.
    #[serde(default)]
    pub playback_ready: bool,
}

/// Wrapper-v2 daemon `GET /health` preflight (#853).
///
/// Issues a 3-second HTTP GET against `{wrapper_url}/health`. The
/// wrapper-v2 daemon's `/health` returns `200 OK` with the runtime
/// flags JSON when the supervisor + worker are both up; any other
/// response — including connection refused — surfaces as a yellow
/// toast on the queue page.
///
/// Returns:
/// - `None` when the daemon responds 200.
/// - `Some(PreflightWarning)` on non-200 status, connection error,
///   or 3-second timeout.
///
/// Every message names the address with its query string and any name
/// and password removed, and cleans the web library's error the same way
/// (see `http_error_for_message`). These messages are written to the
/// activity log file on disk as well as shown, and the wrapper-v2 address
/// can carry a sign-in token (#1215, finding 3).
pub async fn check_wrapper_v2_health(wrapper_url: &str) -> Option<PreflightWarning> {
    let safe_url = crate::services::download_queue::redact_url_query(wrapper_url);
    let url = format!("{}/health", wrapper_url.trim_end_matches('/'));
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return Some(PreflightWarning {
                check: PreflightCheck::WrapperV2Health,
                message: format!("Failed to build HTTP client for wrapper-v2 preflight: {err}"),
            });
        }
    };
    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => None,
        Ok(resp) => Some(PreflightWarning {
            check: PreflightCheck::WrapperV2Health,
            message: format!(
                "Wrapper-v2 daemon at {safe_url} returned HTTP {} from GET /health — check the container logs",
                resp.status()
            ),
        }),
        Err(err) if err.is_timeout() => Some(PreflightWarning {
            check: PreflightCheck::WrapperV2Health,
            message: format!(
                "Wrapper-v2 daemon at {safe_url} timed out after 3s — is the container running?"
            ),
        }),
        Err(err) => Some(PreflightWarning {
            check: PreflightCheck::WrapperV2Health,
            message: format!(
                "Wrapper-v2 daemon at {safe_url} unreachable — {}. \
                 Downloads are set to use the wrapper, so it must be running.",
                http_error_for_message(err)
            ),
        }),
    }
}

/// Fetches the wrapper-v2 `/me` payload to determine auth state and
/// runtime readiness (#853). Returns `Ok(WrapperV2Me)` on success;
/// the caller decides whether to fail the preflight or auto-login.
///
/// The error text never contains the address's query string or any name
/// and password in it, nor the web library's own copy of the address.
/// It reaches the activity log file on disk through
/// [`check_wrapper_v2_auth`], and the Settings screen through the
/// sign-in status command, and the address can carry a sign-in token
/// (#1215, finding 3).
pub async fn fetch_wrapper_v2_me(wrapper_url: &str) -> Result<WrapperV2Me, String> {
    read_wrapper_v2_me(wrapper_url)
        .await
        .map_err(|failure| failure.message)
}

/// Why `/me` could not be read.
struct MeFailure {
    /// Already cleaned of the address's query string and sign-in details.
    message: String,
    /// The wrapper did not answer (completely) in time.
    timed_out: bool,
    /// Something answered, but not the way a wrapper with `/me` answers
    /// (there is no such page, or the reply is not what it sends).
    not_this_wrapper: bool,
}

impl From<String> for MeFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            timed_out: false,
            not_this_wrapper: false,
        }
    }
}

/// [`fetch_wrapper_v2_me`], also saying whether the failure was a timeout.
async fn read_wrapper_v2_me(wrapper_url: &str) -> Result<WrapperV2Me, MeFailure> {
    let url = format!("{}/me", wrapper_url.trim_end_matches('/'));
    let safe_url = crate::services::download_queue::redact_url_query(&url);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    let resp = client.get(&url).send().await.map_err(|e| {
        let timed_out = e.is_timeout();
        MeFailure {
            message: format!("GET {safe_url} failed: {}", http_error_for_message(e)),
            timed_out,
            not_this_wrapper: false,
        }
    })?;
    let wrong_answer = |message: String| MeFailure {
        message,
        timed_out: false,
        not_this_wrapper: true,
    };
    if !resp.status().is_success() {
        let message = format!("GET {safe_url} returned HTTP {}", resp.status());
        return Err(if resp.status() == reqwest::StatusCode::NOT_FOUND {
            wrong_answer(message)
        } else {
            message.into()
        });
    }
    match read_limited_json(resp).await {
        ReplyBody::Json(v) => serde_json::from_value::<WrapperV2Me>(v)
            .map_err(|_| wrong_answer("Failed to parse /me JSON: unexpected reply".to_string())),
        ReplyBody::TooLarge => Err(wrong_answer(
            "The wrapper's /me reply was too large to read".to_string(),
        )),
        ReplyBody::Unreadable => Err(wrong_answer(
            "Failed to parse /me JSON: unreadable reply".to_string(),
        )),
        ReplyBody::TimedOut => Err(MeFailure {
            message: format!("GET {safe_url} timed out before the whole reply arrived"),
            timed_out: true,
            not_this_wrapper: false,
        }),
    }
}

/// Wrapper-v2 auth-state preflight (#853).
///
/// Calls [`fetch_wrapper_v2_me`] and inspects `auth.state`. Surfaces
/// a yellow toast when the wrapper is reachable but logged-out — the
/// user must complete a `POST /login` flow before the next download
/// will succeed (otherwise GAMDL ≥ 3.6 would interactively prompt
/// on stdin, deadlocking the subprocess).
///
/// Like [`check_wrapper_v2_health`], every message names the address
/// cleaned of its query string and any name and password, because these
/// messages are written to the activity log file on disk (#1215,
/// finding 3). The error from [`fetch_wrapper_v2_me`] is already clean.
pub async fn check_wrapper_v2_auth(wrapper_url: &str) -> Option<PreflightWarning> {
    let safe_url = crate::services::download_queue::redact_url_query(wrapper_url);
    match read_wrapper_v2_me(wrapper_url).await {
        Ok(me) => {
            // Capture the daemon version for diagnostics either way —
            // useful for correlating version-skew failures even on
            // GAMDL releases below the enforcing threshold.
            log::debug!(
                "wrapper-v2 /me reports version {:?} (auth state: {})",
                me.version,
                me.auth.state
            );

            // GAMDL 3.8.2 to 4.0.x exact-match wrapper-v2's `version` field at
            // CLI startup and aborts the process on any mismatch (it
            // hard-requires 0.0.2, the release that added the native
            // TCP decrypt host/port pair). Warn ahead of that failure
            // when we can see a *concrete* mismatch. A daemon that
            // doesn't report `version` at all (`None`) is left alone —
            // only a known-wrong version should block/warn, never an
            // unknown one.
            if crate::services::gamdl_capabilities::supports(
                crate::services::gamdl_capabilities::GamdlFeature::WrapperDecryptHostPort,
            ) {
                if let Some(ref version) = me.version {
                    // The version comes from the one era table, never typed here.
                    let required = crate::services::gamdl_capabilities::required_wrapper_version(
                        crate::services::gamdl_capabilities::detected_wrapper_era()
                            .unwrap_or(crate::services::gamdl_capabilities::WrapperEra::V2Socket),
                    )
                    .unwrap_or_else(|| "0.0.2".to_string());
                    if *version != required {
                        return Some(PreflightWarning {
                            check: PreflightCheck::WrapperV2Auth,
                            message: format!(
                                "The wrapper at {safe_url} is version {version}, but your GAMDL works only with wrapper version {required}. Downloads that use the wrapper will stop. Update the wrapper to {required}, or change GAMDL to the version that goes with {version}."
                            ),
                        });
                    }
                }
            }

            if me.auth.state == "authenticated" {
                // Authenticated, but FairPlay decrypt may still be
                // un-initialised. On GAMDL 3.8.2 to 4.0.x a non-web-codec download
                // would then fail mid-flight with `wrapper-v2: decrypt
                // unavailable (503)` (#319) — the daemon is reachable and
                // signed in, just not ready to decrypt. Surface that as a
                // cheap pre-download warning (restart the daemon) instead of
                // letting tracks start failing. `aac-web` needs no decryptor,
                // so this is informational for AAC-only users.
                if me.runtime.playback_ready {
                    None
                } else {
                    Some(PreflightWarning {
                        check: PreflightCheck::WrapperV2Auth,
                        message: format!(
                            "Wrapper-v2 daemon at {safe_url} is signed in but FairPlay playback is \
                             not ready (playback_ready=false) — ALAC/Atmos/AC3 downloads will fail with \
                             a decrypt error. Restart the wrapper-v2 daemon and check its logs for \
                             Apple-library initialisation. AAC (aac-web) is unaffected."
                        ),
                    })
                }
            } else {
                Some(PreflightWarning {
                    check: PreflightCheck::WrapperV2Auth,
                    message: format!(
                        "Wrapper-v2 daemon at {safe_url} is reachable but not signed in (state: {}). \
                         Use Settings > Wrapper > Sign In before queueing downloads — GAMDL 3.6 would \
                         otherwise prompt for credentials on stdin and hang the subprocess.",
                        me.auth.state
                    ),
                })
            }
        }
        Err(err) => {
            // A wrapper that is really a newer 1.x has no `/me`; say so
            // plainly instead of only "could not query". Not after a
            // timeout: a wrapper that is not answering would only keep the
            // person waiting a second time.
            if !err.timed_out {
                if let Some(hint) = newer_wrapper_hint(wrapper_url, &safe_url).await {
                    return Some(PreflightWarning {
                        check: PreflightCheck::WrapperV2Auth,
                        message: hint,
                    });
                }
            }
            Some(PreflightWarning {
                check: PreflightCheck::WrapperV2Auth,
                message: format!(
                    "Could not query wrapper-v2 auth state at {safe_url}: {}",
                    err.message
                ),
            })
        }
    }
}

// ============================================================
// Wrapper v2 1.x checks (GAMDL 4.1 and newer)
// ============================================================
//
// Wrapper v2 1.0.0 was a rewrite. It has no `/me` and no separate
// decryption port. Instead it answers `GET /info` (what it is),
// `GET /session` (whether it is signed in) and `POST /session/restore`
// (sign back in from the sign-in it saved). GAMDL 4.1 checks `/info` first
// and refuses anything that is not what it expects (4.1.0 and 4.1.1 take
// version 1.0.0 only; 4.1.2 and newer take any stable 1.x). The checks
// below look at the same things GAMDL does, before a download starts, so
// the person gets a plain sentence instead of GAMDL's short "Unexpected
// response" line (which hides the real cause when tracebacks are off).
//
// Everything here that decides something is a pure function fed JSON, so
// it is tested without a network. Every address that appears in a message
// has its query string and any name and password removed first.

/// The exact things GAMDL 4.1 insists on in the wrapper's `/info` answer.
/// The two supported architectures and the profile name each one must
/// carry, copied from GAMDL's own `TEMARI_PROFILES`.
const WRAPPER_PROFILES: [(&str, &str); 2] = [
    ("x86_64", "apple-music-1109-x86_64"),
    ("arm64-v8a", "apple-music-1109-arm64-v8a"),
];

/// The wrapper protocol number GAMDL 4.1 expects.
const WRAPPER_PROTOCOL: i64 = 1;

/// What is wrong with a wrapper's `/info` answer. Each carries only a
/// short, harmless piece of what the wrapper reported (see
/// [`reported_value`]), never free text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrapperInfoProblem {
    /// The answer was not a JSON object at all.
    NotAnObject,
    /// The wrapper's version is not the one this GAMDL needs.
    Version(String),
    /// The wrapper speaks a different protocol number.
    Protocol(String),
    /// The wrapper is built for a processor type GAMDL does not know.
    Architecture(String),
    /// The wrapper's profile does not match its processor type.
    Profile { reported: String, expected: String },
    /// The wrapper cannot give GAMDL what it needs to unlock tracks.
    ContextUnsupported,
    /// The wrapper hands that over in a form GAMDL does not understand.
    ContextFormat(String),
    /// The wrapper unlocks tracks in a way GAMDL does not expect.
    Decryption(String),
}

/// Shows a value the wrapper reported, but only when it is short and made
/// of harmless characters; anything else becomes "missing or invalid".
/// This is the same rule GAMDL applies, so a wrapper (or something
/// pretending to be one) cannot push arbitrary text into our messages and
/// log files.
fn reported_value(value: Option<&serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(s))
            if !s.is_empty()
                && s.len() <= 64
                && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-')) =>
        {
            s.clone()
        }
        Some(serde_json::Value::Number(n)) => match n.as_i64() {
            Some(i) if (0..=9999).contains(&i) => i.to_string(),
            _ => "missing or invalid".to_string(),
        },
        _ => "missing or invalid".to_string(),
    }
}

/// Judges a wrapper's `/info` answer against what GAMDL 4.1 and newer
/// require, in the same order GAMDL checks: version, protocol, processor type,
/// profile, context support, context format, unlocking method.
///
/// `required` is which wrapper versions this GAMDL takes (from
/// `gamdl_capabilities::wrapper_requirement_of`). The reported text is
/// compared as it stands, as GAMDL does. Extra fields in the answer are
/// ignored.
/// A protocol number sent as text ("1") is refused, as GAMDL refuses it.
///
/// # Errors
/// The first thing found wrong.
pub fn judge_wrapper_info(
    info: &serde_json::Value,
    required: &WrapperRequirement,
) -> Result<(), WrapperInfoProblem> {
    let obj = info.as_object().ok_or(WrapperInfoProblem::NotAnObject)?;

    let version = obj.get("version");
    if !version
        .and_then(|v| v.as_str())
        .is_some_and(|v| required.accepts(v))
    {
        return Err(WrapperInfoProblem::Version(reported_value(version)));
    }

    // Must be a whole number equal to 1: text, a decimal or a bool fails.
    let protocol = obj.get("protocol_version");
    let protocol_ok = protocol
        .and_then(|p| if p.is_boolean() { None } else { p.as_i64() })
        .is_some_and(|n| n == WRAPPER_PROTOCOL);
    if !protocol_ok {
        return Err(WrapperInfoProblem::Protocol(reported_value(protocol)));
    }

    let architecture = obj.get("architecture");
    let expected_profile = architecture
        .and_then(|a| a.as_str())
        .and_then(|a| WRAPPER_PROFILES.iter().find(|(name, _)| *name == a))
        .map(|(_, profile)| *profile);
    let Some(expected_profile) = expected_profile else {
        return Err(WrapperInfoProblem::Architecture(reported_value(
            architecture,
        )));
    };

    let profile = obj.get("profile");
    if profile.and_then(|p| p.as_str()) != Some(expected_profile) {
        return Err(WrapperInfoProblem::Profile {
            reported: reported_value(profile),
            expected: expected_profile.to_string(),
        });
    }

    // GAMDL requires the exact value `true`.
    if obj.get("context_supported") != Some(&serde_json::Value::Bool(true)) {
        return Err(WrapperInfoProblem::ContextUnsupported);
    }

    let context_format = obj.get("context_format");
    if context_format.and_then(|c| c.as_str()) != Some("temari") {
        return Err(WrapperInfoProblem::ContextFormat(reported_value(
            context_format,
        )));
    }

    let decryption = obj.get("decryption");
    if decryption.and_then(|d| d.as_str()) != Some("client_side") {
        return Err(WrapperInfoProblem::Decryption(reported_value(decryption)));
    }

    Ok(())
}

impl WrapperInfoProblem {
    /// One plain-English sentence for the person, naming the (already
    /// cleaned) wrapper address and which wrapper versions (`required`) the
    /// installed GAMDL takes.
    #[must_use]
    pub fn plain_sentence(&self, safe_url: &str, required: &WrapperRequirement) -> String {
        let needed = required.label();
        match self {
            Self::NotAnObject => format!(
                "The wrapper at {safe_url} gave an answer that MeedyaDL could not read. \
                 Check that this address really is a Wrapper v2 {needed}."
            ),
            Self::Version(reported) if newer_than_this_gamdl_takes(reported, required) => {
                let from = &crate::services::gamdl_capabilities::support_window()
                    .wrapper_requirements
                    .v2_session_any_1x_from;
                format!(
                    "The wrapper at {safe_url} is version {reported}, but the GAMDL you have \
                     works only with Wrapper v2 {needed}. Update GAMDL to {from} or newer, \
                     which works with this wrapper, or go back to Wrapper v2 {needed}."
                )
            }
            Self::Version(reported) => format!(
                "The wrapper at {safe_url} is version {reported}, but the GAMDL you have \
                 works only with Wrapper v2 {needed}. Update the wrapper to \
                 {needed}, or install a GAMDL release that matches your wrapper."
            ),
            Self::Protocol(reported) => format!(
                "The wrapper at {safe_url} uses protocol {reported}, which the GAMDL you \
                 have does not understand. Use Wrapper v2 {needed}."
            ),
            Self::Architecture(reported) => format!(
                "The wrapper at {safe_url} is built for a processor type ({reported}) that \
                 GAMDL does not support. Use a build of Wrapper v2 {needed} for \
                 x86_64 or arm64-v8a."
            ),
            Self::Profile { reported, expected } => format!(
                "The wrapper at {safe_url} reports the set-up {reported}, but its processor \
                 type needs {expected}. Rebuild or reinstall the wrapper so the two match."
            ),
            Self::ContextUnsupported => format!(
                "The wrapper at {safe_url} says it cannot provide what GAMDL needs to play \
                 protected tracks. Use a build of Wrapper v2 {needed} that supports it."
            ),
            Self::ContextFormat(reported) => format!(
                "The wrapper at {safe_url} provides that in a form ({reported}) the GAMDL \
                 you have does not understand. Use Wrapper v2 {needed}."
            ),
            Self::Decryption(reported) => format!(
                "The wrapper at {safe_url} unlocks tracks in a way ({reported}) the GAMDL \
                 you have does not expect. Use Wrapper v2 {needed}."
            ),
        }
    }
}

/// Is `reported` a newer 1.x wrapper that this GAMDL refuses only because
/// it asks for exactly the first 1.x release (GAMDL 4.1.0 and 4.1.1)? A
/// newer GAMDL takes it, so the advice is different.
fn newer_than_this_gamdl_takes(reported: &str, required: &WrapperRequirement) -> bool {
    let first = &crate::services::gamdl_capabilities::support_window()
        .wrapper_requirements
        .v2_session;
    matches!(required, WrapperRequirement::Exact(exact) if exact == first && reported != exact)
        && WrapperRequirement::StableOneX.accepts(reported)
}

/// What came back from asking a wrapper for `/info`.
#[derive(Debug)]
pub enum WrapperInfoFetch {
    /// A 2xx answer whose body was JSON.
    Answer(serde_json::Value),
    /// HTTP 404: the wrapper has no `/info`, so it is an older one.
    NotFound,
    /// Any other HTTP status.
    Status(u16),
    /// Nothing answered in time.
    TimedOut,
    /// Could not connect (text already cleaned of the address).
    Unreachable(String),
    /// A 2xx answer that was not JSON.
    Unreadable,
    /// A 2xx answer bigger than MeedyaDL will read.
    TooLarge,
}

/// How long the 1.0.0 checks wait for the wrapper. It is generous because
/// the wrapper starts its Apple worker only when first asked, and after a
/// restart it may sign itself back in before it answers.
const WRAPPER_CHECK_SECS: u64 = 15;

/// The longest the whole sign-in check may take, however many requests it
/// makes (each has its own shorter limit). A person starting a download
/// should never wait much longer than this.
const WRAPPER_CHECK_TOTAL_SECS: u64 = 20;

/// The most a wrapper's reply may hold before MeedyaDL refuses to read it
/// (64 KiB; a real answer is a few hundred bytes).
const MAX_WRAPPER_REPLY_BYTES: usize = 64 * 1024;

/// Builds a web client for talking to a wrapper. It NEVER follows a
/// redirect: the sign-in requests carry the Apple password, and a redirect
/// would send it to an address nobody checked.
fn wrapper_client(timeout_secs: u64) -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()
}

/// The small web client the 1.0.0 checks use.
fn wrapper_check_client() -> Option<reqwest::Client> {
    wrapper_client(WRAPPER_CHECK_SECS)
}

/// What reading a wrapper's reply gave.
enum ReplyBody {
    Json(serde_json::Value),
    /// Empty, or not JSON.
    Unreadable,
    /// More than [`MAX_WRAPPER_REPLY_BYTES`].
    TooLarge,
    /// The time limit ran out while the body was still arriving.
    TimedOut,
}

/// Reads a reply as JSON, stopping as soon as it passes the size limit.
async fn read_limited_json(mut resp: reqwest::Response) -> ReplyBody {
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_WRAPPER_REPLY_BYTES as u64)
    {
        return ReplyBody::TooLarge;
    }
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > MAX_WRAPPER_REPLY_BYTES {
                    return ReplyBody::TooLarge;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(e) if e.is_timeout() => return ReplyBody::TimedOut,
            Err(_) => return ReplyBody::Unreadable,
        }
    }
    match serde_json::from_slice(&bytes) {
        Ok(v) => ReplyBody::Json(v),
        Err(_) => ReplyBody::Unreadable,
    }
}

/// A plain-English reason for a failed request to the wrapper (no library
/// text, no address). Written to follow "...whether it is signed in: ".
fn plain_request_failure(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        format!(
            "it did not answer within {WRAPPER_CHECK_SECS} seconds (it may still be starting up)"
        )
    } else if err.is_connect() {
        "nothing answered at that address".to_string()
    } else {
        "the connection to it failed".to_string()
    }
}

/// Asks a wrapper for `GET /info` (it does not use the wrapper's worker,
/// so it answers even while a download is running).
pub async fn fetch_wrapper_info(wrapper_url: &str) -> WrapperInfoFetch {
    fetch_wrapper_info_within(wrapper_url, WRAPPER_CHECK_SECS).await
}

/// [`fetch_wrapper_info`] with a stated time limit in seconds.
async fn fetch_wrapper_info_within(wrapper_url: &str, timeout_secs: u64) -> WrapperInfoFetch {
    let url = format!("{}/info", wrapper_url.trim_end_matches('/'));
    let Some(client) = wrapper_client(timeout_secs) else {
        return WrapperInfoFetch::Unreachable("could not start a web request".to_string());
    };
    match client.get(&url).send().await {
        Ok(resp) => {
            let status = resp.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                WrapperInfoFetch::NotFound
            } else if !status.is_success() {
                WrapperInfoFetch::Status(status.as_u16())
            } else {
                match read_limited_json(resp).await {
                    ReplyBody::Json(v) => WrapperInfoFetch::Answer(v),
                    ReplyBody::Unreadable | ReplyBody::TimedOut => WrapperInfoFetch::Unreadable,
                    ReplyBody::TooLarge => WrapperInfoFetch::TooLarge,
                }
            }
        }
        Err(err) if err.is_timeout() => WrapperInfoFetch::TimedOut,
        Err(err) => WrapperInfoFetch::Unreachable(http_error_for_message(err)),
    }
}

/// Turns a failed `/info` fetch into a warning message, or `None` when the
/// fetch worked. Pure apart from the cleaned address it is given.
fn info_fetch_problem(
    fetch: &WrapperInfoFetch,
    safe_url: &str,
    required: &WrapperRequirement,
) -> Option<String> {
    let needed = required.label();
    match fetch {
        WrapperInfoFetch::Answer(info) => judge_wrapper_info(info, required)
            .err()
            .map(|p| p.plain_sentence(safe_url, required)),
        WrapperInfoFetch::NotFound => Some(format!(
            "The wrapper at {safe_url} looks like an older one (version 0.0.x). The GAMDL \
             you have works only with Wrapper v2 {needed}. Update the wrapper, or \
             install an older GAMDL that matches it."
        )),
        WrapperInfoFetch::Status(code) => Some(format!(
            "The wrapper at {safe_url} answered with an error (HTTP {code}) when asked what \
             it is. Check that the wrapper is running properly."
        )),
        WrapperInfoFetch::TimedOut => Some(format!(
            "The wrapper at {safe_url} did not answer within {WRAPPER_CHECK_SECS} seconds. Is it \
             running? (It can be slow the first time after it starts.)"
        )),
        WrapperInfoFetch::TooLarge => Some(format!(
            "The wrapper at {safe_url} sent an answer that is far larger than a real wrapper \
             sends, so MeedyaDL did not read it. Check that this address really is a Wrapper v2 \
             {needed}."
        )),
        WrapperInfoFetch::Unreachable(why) => Some(format!(
            "The wrapper at {safe_url} could not be reached ({why}). Is it running, and is \
             the Wrapper URL in Settings > Advanced > Wrapper right?"
        )),
        WrapperInfoFetch::Unreadable => Some(format!(
            "The wrapper at {safe_url} gave an answer that MeedyaDL could not read. Check \
             that this address really is a Wrapper v2 {needed}."
        )),
    }
}

/// Whether a wrapper that answered suits the installed GAMDL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrapperFit {
    /// It is a wrapper this GAMDL works with, as far as it can be told.
    Suits,
    /// It is not; the sentence says why.
    DoesNotSuit(String),
    /// MeedyaDL could not tell; the sentence says why.
    Unchecked(String),
}

/// Judges the wrapper answering at `wrapper_url` against the GAMDL release
/// `gamdl_version` (`None` = not known), for Settings > Advanced > Wrapper >
/// Test Connection (#1468). `safe_url` is the address as it may be shown.
///
/// It only reads: `GET /info`, and `GET /me` for a 0.0.x wrapper. It never
/// asks about the sign-in of a 1.x wrapper and never restores one
/// (`docs/decisions/D-007`). The caller must already have checked that the
/// address is on this computer or this network.
pub async fn judge_wrapper_fit(
    wrapper_url: &str,
    safe_url: &str,
    gamdl_version: Option<&str>,
) -> WrapperFit {
    use crate::services::gamdl_capabilities as caps;
    let Some((version, era)) =
        gamdl_version.and_then(|v| caps::wrapper_era_of(v).map(|era| (v, era)))
    else {
        return WrapperFit::Unchecked(
            "MeedyaDL does not know which GAMDL version is installed, so it cannot tell \
             whether this wrapper suits it."
                .to_string(),
        );
    };
    let requirement = caps::wrapper_requirement_of(version);
    let fetch = fetch_wrapper_info(wrapper_url).await;

    if era == caps::WrapperEra::V2Session {
        let required = requirement.unwrap_or(WrapperRequirement::StableOneX);
        return match info_fetch_problem(&fetch, safe_url, &required) {
            None => WrapperFit::Suits,
            Some(why) => match fetch {
                WrapperInfoFetch::Status(_)
                | WrapperInfoFetch::TimedOut
                | WrapperInfoFetch::Unreachable(_) => WrapperFit::Unchecked(why),
                _ => WrapperFit::DoesNotSuit(why),
            },
        };
    }

    // Older GAMDL. A Wrapper v2 1.x says what it is at `/info`.
    if let WrapperInfoFetch::Answer(info) = &fetch {
        // Only a short, harmless version is ever repeated in a message.
        let reported = reported_value(info.get("version"));
        if info.get("version").is_some_and(|v| v.is_string())
            && WrapperRequirement::StableOneX.accepts(&reported)
        {
            return WrapperFit::DoesNotSuit(newer_wrapper_sentence(
                safe_url,
                &reported,
                requirement.as_ref(),
                caps::current_platform_id(),
            ));
        }
    }
    let Some(required) = requirement else {
        return WrapperFit::Unchecked(
            "The original wrapper reports no version, so MeedyaDL cannot check it any further."
                .to_string(),
        );
    };
    let needed = required.label();
    match read_wrapper_v2_me(wrapper_url).await {
        Ok(me) => match me.version.map(serde_json::Value::String) {
            Some(raw) if raw.as_str().is_some_and(|v| required.accepts(v)) => WrapperFit::Suits,
            Some(raw) => {
                let reported = reported_value(Some(&raw));
                // GAMDL 3.6 to 3.8.1 never compare versions, so a difference
                // there is not proof that downloads will fail.
                if era == caps::WrapperEra::V2Http {
                    WrapperFit::Unchecked(format!(
                        "The wrapper at {safe_url} is version {reported}. Your GAMDL goes with \
                         Wrapper v2 {needed} but does not check this itself, so downloads that \
                         use the wrapper may fail."
                    ))
                } else {
                    WrapperFit::DoesNotSuit(format!(
                        "The wrapper at {safe_url} is version {reported}, but your GAMDL works \
                         only with Wrapper v2 {needed}."
                    ))
                }
            }
            None => WrapperFit::Unchecked(format!(
                "The wrapper at {safe_url} did not say which version it is. Your GAMDL goes \
                 with Wrapper v2 {needed}."
            )),
        },
        Err(failure) if failure.not_this_wrapper => WrapperFit::DoesNotSuit(format!(
            "What answered at {safe_url} does not answer like Wrapper v2 {needed}, which your \
             GAMDL needs. Check the address and which wrapper is running."
        )),
        Err(_) => WrapperFit::Unchecked(format!(
            "The wrapper at {safe_url} could not be asked which version it is. Try again in a \
             moment."
        )),
    }
}

/// Whether a wrapper has an Apple Music sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapperSessionState {
    /// Signed in and ready.
    Authenticated,
    /// Not signed in (it may be able to restore a saved sign-in).
    LoggedOut,
    /// Anything else, or an answer without a state.
    Other,
}

/// Reads the `state` out of a wrapper's `/session` answer. Only the exact
/// words the wrapper uses count; anything else is `Other`.
#[must_use]
pub fn parse_session_state(body: &serde_json::Value) -> WrapperSessionState {
    match body.get("state").and_then(|s| s.as_str()) {
        Some("authenticated") => WrapperSessionState::Authenticated,
        Some("logged_out") => WrapperSessionState::LoggedOut,
        _ => WrapperSessionState::Other,
    }
}

/// The result of one request to a `/session` route.
enum SessionReply {
    /// 2xx with the state read from the body.
    State(WrapperSessionState),
    /// HTTP 503: the wrapper is busy (for example mid-download). This is
    /// never a fault.
    Busy,
    /// Some other failure; the text is already cleaned.
    Failed(String),
}

/// `GET /session`.
async fn read_wrapper_session(client: &reqwest::Client, base: &str) -> SessionReply {
    match client.get(format!("{base}/session")).send().await {
        Ok(resp) if resp.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE => SessionReply::Busy,
        Ok(resp) if resp.status().is_success() => match read_limited_json(resp).await {
            ReplyBody::Json(v) => SessionReply::State(parse_session_state(&v)),
            ReplyBody::Unreadable | ReplyBody::TimedOut => {
                SessionReply::Failed("its answer could not be read".to_string())
            }
            ReplyBody::TooLarge => SessionReply::Failed(
                "its answer was far larger than a real wrapper sends, so it was not read"
                    .to_string(),
            ),
        },
        Ok(resp) => SessionReply::Failed(format!("it answered with HTTP {}", resp.status())),
        Err(err) => SessionReply::Failed(plain_request_failure(&err)),
    }
}

/// Wrapper v2 1.x pre-download check (GAMDL 4.1 and newer).
///
/// 1. `/info` must describe a wrapper this GAMDL takes (which versions
///    depends on the detected GAMDL; when that cannot be told, any stable
///    1.x, so that nobody is warned on a guess).
/// 2. `/session` must say it is signed in. If it says signed out, the
///    wrapper is asked once to restore its saved sign-in (the same thing
///    GAMDL does at the start of every run) and read again.
///
/// **This is the only place MeedyaDL may ask the wrapper to restore a
/// sign-in.** The maintainer decided this
/// (`docs/decisions/D-007-restore-saved-wrapper-sign-in-before-downloads-only.md`,
/// #1459): only the check just before a download may restore; the Settings
/// status check ([`wrapper_session_state`]) is read-only so it can never
/// undo a sign-out.
///
/// A busy wrapper (HTTP 503 at any point after `/info`) is not reported as
/// a fault: a download may be using it. The one exception is a busy wrapper
/// that is waiting for a sign-in code, which is said plainly. Every message
/// names the address with its query string and any name and password
/// removed.
pub async fn check_wrapper_session(wrapper_url: &str) -> Option<PreflightWarning> {
    let required = crate::services::gamdl_capabilities::detected_wrapper_requirement()
        .unwrap_or(WrapperRequirement::StableOneX);
    check_wrapper_session_requiring(wrapper_url, &required).await
}

/// [`check_wrapper_session`] for a stated requirement, so that the check
/// does not depend on which GAMDL has been detected.
async fn check_wrapper_session_requiring(
    wrapper_url: &str,
    required: &WrapperRequirement,
) -> Option<PreflightWarning> {
    match tokio::time::timeout(
        std::time::Duration::from_secs(WRAPPER_CHECK_TOTAL_SECS),
        check_wrapper_session_steps(wrapper_url, required),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(_) => Some(PreflightWarning {
            check: PreflightCheck::WrapperV2Auth,
            message: format!(
                "The wrapper at {} is taking a long time to answer, so MeedyaDL could not \
                 check whether it is signed in. The download will go ahead; if it fails, \
                 check the wrapper in Settings > Advanced > Wrapper.",
                crate::services::download_queue::redact_url_query(wrapper_url)
            ),
        }),
    }
}

/// The steps of [`check_wrapper_session`], without the overall time limit.
async fn check_wrapper_session_steps(
    wrapper_url: &str,
    required: &WrapperRequirement,
) -> Option<PreflightWarning> {
    let safe_url = crate::services::download_queue::redact_url_query(wrapper_url);
    let warn = |message: String| {
        Some(PreflightWarning {
            check: PreflightCheck::WrapperV2Auth,
            message,
        })
    };

    let fetch = fetch_wrapper_info(wrapper_url).await;
    if let Some(message) = info_fetch_problem(&fetch, &safe_url, required) {
        return warn(message);
    }

    let base = wrapper_url.trim_end_matches('/');
    let client = wrapper_check_client()?;
    let mut state = match read_wrapper_session(&client, base).await {
        SessionReply::Busy => return busy_wrapper_outcome(wrapper_url, &safe_url).await,
        SessionReply::Failed(why) => {
            return warn(format!(
                "Could not ask the wrapper at {safe_url} whether it is signed in: {why}."
            ));
        }
        SessionReply::State(s) => s,
    };

    if state == WrapperSessionState::LoggedOut {
        // Ask it to sign itself back in from what it saved. A refusal (for
        // example "nothing saved", HTTP 404) is fine: we simply read again.
        // A busy wrapper means a download (or a waiting sign-in) is using it.
        match client.post(format!("{base}/session/restore")).send().await {
            Ok(resp) if resp.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE => {
                return busy_wrapper_outcome(wrapper_url, &safe_url).await;
            }
            _ => {}
        }
        state = match read_wrapper_session(&client, base).await {
            SessionReply::Busy => return busy_wrapper_outcome(wrapper_url, &safe_url).await,
            SessionReply::Failed(why) => {
                return warn(format!(
                    "Could not ask the wrapper at {safe_url} whether it is signed in: {why}."
                ));
            }
            SessionReply::State(s) => s,
        };
    }

    if state == WrapperSessionState::Authenticated {
        None
    } else {
        warn(format!(
            "The wrapper at {safe_url} is running but not signed in to Apple Music. Sign in \
             from Settings > Advanced > Wrapper before queueing downloads."
        ))
    }
}

/// A busy wrapper is normally a download using it, which is no fault. But the
/// wrapper also stops answering while a sign-in waits for a verification code
/// that nobody entered. Asking `GET /session/challenge` (it does not need the
/// wrapper's lock) tells the two apart. Says nothing for an ordinary busy
/// wrapper.
async fn busy_wrapper_outcome(wrapper_url: &str, safe_url: &str) -> Option<PreflightWarning> {
    match pending_challenge_id(wrapper_url).await {
        Ok(Some(_)) => Some(PreflightWarning {
            check: PreflightCheck::WrapperV2Auth,
            message: format!(
                "A sign-in code is waiting for the wrapper at {safe_url}. Enter it, or cancel \
                 the sign-in, in Settings > Advanced > Wrapper. The wrapper cannot download \
                 until then."
            ),
        }),
        _ => None,
    }
}

/// Which pre-download checks apply to a GAMDL release's wrapper era.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EraChecks {
    /// Wrapper v1: the account address is reachable.
    pub v1_account: bool,
    /// Wrapper v1: the m3u8 socket is reachable.
    pub v1_m3u8: bool,
    /// Wrapper v2: `GET /health` answers.
    pub v2_health: bool,
    /// Wrapper v2 0.0.x: `GET /me` shows a signed-in, ready wrapper.
    pub v2_me_auth: bool,
    /// Wrapper v2 1.x: `/info` and `/session` checks.
    pub v2_session: bool,
    /// The separate decryption port is reachable.
    pub decrypt_probe: bool,
}

/// Decides which checks run. An unknown era (version not detected) is
/// treated like the original wrapper, exactly as the feature gates
/// (which are all false for an unknown version) did before. Only the
/// 1.x era runs the new session checks; no other era changes.
///
/// `m3u8_supported` is `GamdlFeature::WrapperM3u8Ip` and
/// `decrypt_port_supported` is `GamdlFeature::WrapperDecryptHostPort`
/// (which stops at 4.1, so the 1.x era never probes a decryption port).
#[must_use]
pub fn checks_for_era(
    use_wrapper: bool,
    era: Option<crate::services::gamdl_capabilities::WrapperEra>,
    m3u8_supported: bool,
    decrypt_port_supported: bool,
) -> EraChecks {
    use crate::services::gamdl_capabilities::WrapperEra;
    if !use_wrapper {
        return EraChecks::default();
    }
    match era {
        None | Some(WrapperEra::V1) => EraChecks {
            v1_account: true,
            v1_m3u8: m3u8_supported,
            decrypt_probe: true,
            ..EraChecks::default()
        },
        Some(WrapperEra::V2Http) => EraChecks {
            v2_health: true,
            v2_me_auth: true,
            ..EraChecks::default()
        },
        Some(WrapperEra::V2Socket) => EraChecks {
            v2_health: true,
            v2_me_auth: true,
            decrypt_probe: decrypt_port_supported,
            ..EraChecks::default()
        },
        Some(WrapperEra::V2Session) => EraChecks {
            v2_health: true,
            v2_session: true,
            ..EraChecks::default()
        },
    }
}

/// How long the extra "is this a newer wrapper?" question may take. It only
/// improves the wording of a warning, so it must not hold up a download.
const WRAPPER_HINT_SECS: u64 = 3;

/// When the older `/me` check fails, a wrapper that is really a newer
/// 1.x one deserves a clearer sentence than "could not query". Returns
/// that sentence only when `/info` answers, quickly, with a stable 1.x
/// version.
async fn newer_wrapper_hint(wrapper_url: &str, safe_url: &str) -> Option<String> {
    let WrapperInfoFetch::Answer(info) =
        fetch_wrapper_info_within(wrapper_url, WRAPPER_HINT_SECS).await
    else {
        return None;
    };
    // Only a short, harmless version is ever repeated in a message.
    let version = reported_value(info.get("version"));
    if !info.get("version").is_some_and(|v| v.is_string())
        || !WrapperRequirement::StableOneX.accepts(&version)
    {
        return None;
    }
    Some(newer_wrapper_sentence(
        safe_url,
        &version,
        crate::services::gamdl_capabilities::detected_wrapper_requirement().as_ref(),
        crate::services::gamdl_capabilities::current_platform_id(),
    ))
}

/// The words of [`newer_wrapper_hint`]. Pure.
///
/// It leads with going back to the wrapper the installed GAMDL takes
/// (`needed`; `None` when that is not known). Updating GAMDL is mentioned
/// only where this platform may install a GAMDL that takes any 1.x wrapper
/// (some platforms are held at an older release), and is called an untested
/// trial, which it is.
fn newer_wrapper_sentence(
    safe_url: &str,
    version: &str,
    needed: Option<&WrapperRequirement>,
    platform_id: &str,
) -> String {
    use crate::services::gamdl_capabilities as caps;
    let go_back = match needed {
        Some(r) => format!("Go back to Wrapper v2 {}.", r.label()),
        None => "Go back to the older wrapper that goes with your GAMDL.".to_string(),
    };
    // The first 1.x release also suits GAMDL 4.1.0 and 4.1.1, but naming
    // one GAMDL that takes every 1.x keeps the advice simple and true.
    let from = &caps::support_window()
        .wrapper_requirements
        .v2_session_any_1x_from;
    let may_install = caps::platform_held_back_at(platform_id).is_none_or(|cap| {
        matches!(
            (caps::numeric_version(cap), caps::numeric_version(from)),
            (Some(cap), Some(from)) if cap >= from
        )
    });
    let trial = if may_install {
        format!(
            " Or, as an untested trial, use GAMDL {from} or newer (Settings > Tools > \
             GAMDL Version Management)."
        )
    } else {
        String::new()
    };
    format!(
        "The wrapper at {safe_url} is the newer Wrapper v2 {version}, but the GAMDL you \
         have works with an older wrapper. {go_back}{trial}"
    )
}

/// Which sign-in check goes with a GAMDL release's wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInCheck {
    /// Wrapper v2 0.0.x: `GET /me` ([`check_wrapper_v2_auth`]).
    Me,
    /// Wrapper v2 1.x: `/info` then `/session` ([`check_wrapper_session`]).
    Session,
}

/// The sign-in check to run for the chosen [`EraChecks`], if any. Pure.
#[must_use]
pub fn sign_in_check_for(checks: EraChecks) -> Option<SignInCheck> {
    if checks.v2_session {
        Some(SignInCheck::Session)
    } else if checks.v2_me_auth {
        Some(SignInCheck::Me)
    } else {
        None
    }
}

/// Runs one [`SignInCheck`] against the wrapper.
pub async fn run_sign_in_check(check: SignInCheck, wrapper_url: &str) -> Option<PreflightWarning> {
    match check {
        SignInCheck::Me => check_wrapper_v2_auth(wrapper_url).await,
        SignInCheck::Session => check_wrapper_session(wrapper_url).await,
    }
}

// ============================================================
// Wrapper-v2 Interactive Sign-In (#1029)
// ============================================================
//
// wrapper-v2 is a self-authenticating daemon: it runs Apple's own
// sign-in flow and mints its own tokens. Its only credential input is
// `POST /login` (Apple ID + password) followed by `POST /login/2fa`
// when Apple demands a two-factor code — it accepts no cookie jar,
// Music-User-Token, or Keychain handoff. These helpers drive that flow
// from the GUI so users never touch the out-of-band `wrapper-account.sh`
// terminal helper. The Apple password is held only for the duration of a
// single request and is never logged, persisted, or echoed back.

/// Result of a wrapper-v2 `POST /login` or `POST /login/2fa` attempt (#1029).
///
/// `status` is one of exactly four values the frontend switches on:
/// - `"authenticated"` — HTTP 200: the daemon now holds a valid Apple session.
/// - `"awaiting_2fa"`   — HTTP 202: Apple demanded a 2FA code; call
///   [`wrapper_v2_submit_2fa`] next.
/// - `"failed"`         — HTTP 401: Apple rejected the credentials/code.
/// - `"error"`          — any other status or a transport error; `message`
///   carries a human-readable explanation.
///
/// `message` never contains the submitted credentials.
#[derive(Debug, Clone, serde::Serialize)]
pub struct WrapperV2LoginResult {
    pub status: String,
    pub message: Option<String>,
}

/// Shared POST driver for the two wrapper-v2 login endpoints (#1029).
///
/// Sends `body` as JSON to `{wrapper_url}{path}` with a 60-second timeout
/// (Apple's sign-in round-trip can be slow) and maps the daemon's verified
/// status codes to a [`WrapperV2LoginResult`]. The request body — which
/// carries the Apple password or the 2FA code — is never logged; `reqwest`'s
/// error `Display` includes at most the URL, never the body.
async fn post_wrapper_login_endpoint(
    wrapper_url: &str,
    path: &str,
    body: serde_json::Value,
) -> WrapperV2LoginResult {
    let url = format!("{}{}", wrapper_url.trim_end_matches('/'), path);
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return WrapperV2LoginResult {
                status: "error".into(),
                message: Some(format!("Failed to build HTTP client: {err}")),
            };
        }
    };
    let resp = match client.post(&url).json(&body).send().await {
        Ok(r) => r,
        Err(err) if err.is_timeout() => {
            return WrapperV2LoginResult {
                status: "error".into(),
                message: Some(
                    "Timed out after 60s talking to the wrapper — is the daemon running and reachable?".into(),
                ),
            };
        }
        Err(err) => {
            // Cleaned, because the web library's error text carries the
            // full address, and the address can carry a sign-in token
            // (#1215, finding 3). This goes to the Settings screen rather
            // than the activity log, but the rule is the same everywhere.
            return WrapperV2LoginResult {
                status: "error".into(),
                message: Some(format!(
                    "Could not reach the wrapper: {}",
                    http_error_for_message(err)
                )),
            };
        }
    };
    // Map the daemon's verified status family (wrapper-v2
    // `src/rust/main.rs` routing) to the frontend contract.
    match resp.status().as_u16() {
        200 => WrapperV2LoginResult {
            status: "authenticated".into(),
            message: None,
        },
        202 => WrapperV2LoginResult {
            status: "awaiting_2fa".into(),
            message: Some(
                "Apple requires a two-factor code — enter the 6-digit code sent to your trusted device."
                    .into(),
            ),
        },
        401 => WrapperV2LoginResult {
            status: "failed".into(),
            message: Some(
                "Apple rejected the sign-in. Check the Apple ID, and use an app-specific password \
                 (appleid.apple.com > Sign-In and Security > App-Specific Passwords)."
                    .into(),
            ),
        },
        409 => WrapperV2LoginResult {
            status: "error".into(),
            message: Some(
                "The wrapper reports a conflicting login state (409) — it may already be signing in or \
                 signed in. Check the status, or sign out first."
                    .into(),
            ),
        },
        400 => WrapperV2LoginResult {
            status: "error".into(),
            message: Some("The wrapper rejected the request (400) — a required field was missing.".into()),
        },
        503 => WrapperV2LoginResult {
            status: "error".into(),
            message: Some(
                "The wrapper's Apple worker isn't ready yet (503) — wait a few seconds after starting \
                 the container, then retry."
                    .into(),
            ),
        },
        504 => WrapperV2LoginResult {
            status: "error".into(),
            message: Some("The wrapper timed out talking to Apple (504) — retry in a moment.".into()),
        },
        other => WrapperV2LoginResult {
            status: "error".into(),
            message: Some(format!("The wrapper returned an unexpected HTTP {other}.")),
        },
    }
}

/// Drives wrapper-v2's `POST /login` with an Apple ID + password (#1029).
///
/// See [`WrapperV2LoginResult`] for the status contract. The password is
/// held only for the duration of this call — never logged or persisted.
/// An **app-specific** password (appleid.apple.com) is strongly preferred
/// over the primary Apple ID password.
pub async fn wrapper_v2_login(
    wrapper_url: &str,
    username: &str,
    password: &str,
) -> WrapperV2LoginResult {
    post_wrapper_login_endpoint(
        wrapper_url,
        "/login",
        serde_json::json!({ "username": username, "password": password }),
    )
    .await
}

/// Drives wrapper-v2's `POST /login/2fa` with the Apple two-factor code
/// after [`wrapper_v2_login`] returned `"awaiting_2fa"` (#1029).
pub async fn wrapper_v2_submit_2fa(wrapper_url: &str, code: &str) -> WrapperV2LoginResult {
    post_wrapper_login_endpoint(
        wrapper_url,
        "/login/2fa",
        serde_json::json!({ "code": code }),
    )
    .await
}

/// Clears the wrapper-v2 session via `DELETE /login` (#1029).
///
/// This is an in-memory clear on the daemon side; a persisted on-disk
/// session under `WRAPPER_BASE_DIR` may still allow a no-credential
/// restore on the next daemon restart (that is a container-volume
/// concern, not something MeedyaDL controls).
pub async fn wrapper_v2_logout(wrapper_url: &str) -> Result<(), String> {
    let url = format!("{}/login", wrapper_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    // Both the address and the library's error are cleaned before they
    // go into the message — the same rule, and reason, as the checks
    // above (#1215, finding 3).
    let resp = client.delete(&url).send().await.map_err(|e| {
        format!(
            "DELETE {} failed: {}",
            crate::services::download_queue::redact_url_query(&url),
            http_error_for_message(e)
        )
    })?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "Wrapper returned HTTP {} from DELETE /login",
            resp.status()
        ))
    }
}

// ------------------------------------------------------------
// Wrapper v2 1.0.0 sign-in (GAMDL 4.1 and newer)
// ------------------------------------------------------------
//
// The 1.0.0 wrapper replaced `/login`, `/login/2fa` and `DELETE /login`
// with `/session/login`, `/session/challenge` and `/session/close`. A
// sign-in that needs a two-factor code answers HTTP 202; a wrong password
// is HTTP 502 with the error code `authentication_failed`, so the code in
// the body is what counts, never the status alone. The Apple password and
// the six-digit code are held only for one request, are never logged and
// never appear in any message built here.

/// Which half of the sign-in a reply belongs to (the words differ).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStep {
    /// The Apple ID and password.
    Login,
    /// The six-digit two-factor code.
    Code,
}

/// Reads the `error.code` out of a 1.0.0 wrapper's error body.
fn session_error_code(body: &serde_json::Value) -> Option<&str> {
    body.get("error")
        .and_then(|e| e.get("code"))
        .and_then(|c| c.as_str())
}

/// Turns one 1.0.0 sign-in reply (HTTP status plus body) into a result the
/// Settings screen can show. Pure: no password or code ever reaches it, and
/// the message is built only from fixed words.
#[must_use]
pub fn map_session_reply(
    status: u16,
    body: &serde_json::Value,
    step: SessionStep,
) -> WrapperV2LoginResult {
    let error = |m: &str| WrapperV2LoginResult {
        status: "error".into(),
        message: Some(m.to_string()),
    };
    let failed = |m: &str| WrapperV2LoginResult {
        status: "failed".into(),
        message: Some(m.to_string()),
    };
    match status {
        200 => WrapperV2LoginResult {
            status: "authenticated".into(),
            message: None,
        },
        202 => {
            if body.get("kind").and_then(|k| k.as_str()) == Some("two_factor") {
                // After a code was sent, a fresh request for a code means the
                // wrapper did not accept the last one but is asking again
                // (it allows up to three attempts).
                let text = match step {
                    SessionStep::Login => {
                        "Apple needs a verification code. Enter the 6-digit code sent to your \
                         trusted device."
                    }
                    SessionStep::Code => {
                        "That code was not accepted. The wrapper is asking for a code again; \
                         enter the newest 6-digit code sent to your trusted device."
                    }
                };
                WrapperV2LoginResult {
                    status: "awaiting_2fa".into(),
                    message: Some(text.into()),
                }
            } else {
                error(
                    "Apple asked for a kind of check that MeedyaDL cannot complete. Sign in \
                     another way, or try again later.",
                )
            }
        }
        _ => match session_error_code(body) {
            Some("authentication_failed") => match step {
                SessionStep::Login => failed(
                    "Apple did not accept the Apple ID or password. Check them and try again. \
                     An app-specific password works best.",
                ),
                SessionStep::Code => failed(
                    "That code was not accepted, and this sign-in has ended. Close this box and \
                     sign in again to get a fresh code.",
                ),
            },
            Some("invalid_auth_code") => failed("The code must be exactly 6 digits."),
            Some("challenge_expired")
            | Some("no_pending_challenge")
            | Some("invalid_challenge") => error(
                "The code was not accepted in time, or the sign-in is no longer waiting \
                     for one. Start the sign-in again.",
            ),
            Some("already_authenticated") => error("The wrapper is already signed in."),
            Some("worker_busy") => error(
                "The wrapper is busy right now (a download may be using it). Try again in a \
                 few seconds.",
            ),
            _ if status == 503 => error(
                "The wrapper is not ready yet. Wait a few seconds after starting it, then \
                 try again.",
            ),
            _ if status == 409 => error(
                "The wrapper is in the middle of something else. Wait a moment and try again.",
            ),
            _ => error(&format!(
                "The wrapper gave an answer MeedyaDL did not expect (HTTP {status})."
            )),
        },
    }
}

/// Sends one request to a `/session` route and returns the HTTP status and
/// JSON body (an empty or unreadable body becomes `null`). `Err` carries a
/// plain sentence with the address cleaned; the request body (which may hold
/// the password or code) is never part of any message.
async fn session_request(
    wrapper_url: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<serde_json::Value>,
    timeout_secs: u64,
) -> Result<(u16, serde_json::Value), String> {
    let url = format!("{}{}", wrapper_url.trim_end_matches('/'), path);
    let client = wrapper_client(timeout_secs)
        .ok_or_else(|| "MeedyaDL could not start a web request.".to_string())?;
    let mut request = client.request(method, &url);
    if let Some(b) = body {
        request = request.json(&b);
    }
    let resp = request.send().await.map_err(|err| {
        if err.is_timeout() {
            format!(
                "The wrapper did not answer within {timeout_secs} seconds. Is it running and \
                 reachable?"
            )
        } else {
            let why = plain_request_failure(&err);
            format!("Could not reach the wrapper: {why}.")
        }
    })?;
    let status = resp.status().as_u16();
    let value = match read_limited_json(resp).await {
        ReplyBody::Json(v) => v,
        ReplyBody::Unreadable | ReplyBody::TimedOut => serde_json::Value::Null,
        ReplyBody::TooLarge => {
            return Err(
                "The wrapper sent an answer far larger than a real wrapper sends, so \
                 MeedyaDL did not read it."
                    .to_string(),
            );
        }
    };
    Ok((status, value))
}

/// Signs a Wrapper v2 1.0.0 in with an Apple ID and password
/// (`POST /session/login`). HTTP 202 means a two-factor code is needed.
pub async fn wrapper_session_login(
    wrapper_url: &str,
    username: &str,
    password: &str,
) -> WrapperV2LoginResult {
    match session_request(
        wrapper_url,
        reqwest::Method::POST,
        "/session/login",
        Some(serde_json::json!({ "username": username, "password": password })),
        60,
    )
    .await
    {
        Ok((status, body)) => map_session_reply(status, &body, SessionStep::Login),
        Err(message) => WrapperV2LoginResult {
            status: "error".into(),
            message: Some(message),
        },
    }
}

/// Finds the sign-in that is waiting for a code (`GET /session/challenge`)
/// and returns its identifier. The identifier is never logged or returned
/// to the page.
async fn pending_challenge_id(wrapper_url: &str) -> Result<Option<String>, String> {
    let (status, body) = session_request(
        wrapper_url,
        reqwest::Method::GET,
        "/session/challenge",
        None,
        10,
    )
    .await?;
    if (200..300).contains(&status) {
        Ok(body
            .get("challenge_id")
            .and_then(|v| v.as_str())
            .map(str::to_string))
    } else if status == 404 {
        Ok(None)
    } else {
        Err(map_session_reply(status, &body, SessionStep::Code)
            .message
            .unwrap_or_else(|| "The wrapper could not be asked about the sign-in.".into()))
    }
}

/// Sends the six-digit code for the waiting sign-in
/// (`POST /session/challenge`). The code must be exactly six digits; an
/// empty code cancels the waiting sign-in.
async fn session_answer_challenge(wrapper_url: &str, code: &str) -> WrapperV2LoginResult {
    let id = match pending_challenge_id(wrapper_url).await {
        Ok(Some(id)) => id,
        Ok(None) => {
            return WrapperV2LoginResult {
                status: "error".into(),
                message: Some(
                    "The sign-in is no longer waiting for a code. Start the sign-in again.".into(),
                ),
            };
        }
        Err(message) => {
            return WrapperV2LoginResult {
                status: "error".into(),
                message: Some(message),
            };
        }
    };
    match session_request(
        wrapper_url,
        reqwest::Method::POST,
        "/session/challenge",
        Some(serde_json::json!({ "challenge_id": id, "code": code })),
        60,
    )
    .await
    {
        Ok((status, body)) => map_session_reply(status, &body, SessionStep::Code),
        Err(message) => WrapperV2LoginResult {
            status: "error".into(),
            message: Some(message),
        },
    }
}

/// Submits the two-factor code to a Wrapper v2 1.0.0. Anything that is not
/// exactly six digits is refused here without asking the wrapper.
pub async fn wrapper_session_submit_code(wrapper_url: &str, code: &str) -> WrapperV2LoginResult {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return WrapperV2LoginResult {
            status: "failed".into(),
            message: Some("The code must be exactly 6 digits.".into()),
        };
    }
    session_answer_challenge(wrapper_url, code).await
}

/// Cancels a sign-in that is waiting for a code. A wrapper with nothing
/// waiting is fine; every outcome is quiet because this runs when the box
/// is closed.
pub async fn wrapper_session_cancel_code(wrapper_url: &str) {
    if let Ok(Some(_)) = pending_challenge_id(wrapper_url).await {
        let _ = session_answer_challenge(wrapper_url, "").await;
    }
}

/// Closes a Wrapper v2 1.0.0's session (`POST /session/close`). This only
/// stops the wrapper's Apple worker; the wrapper keeps the sign-in it saved
/// on disk, so it can sign itself back in later (for example at the next
/// download). It does not erase that saved sign-in.
pub async fn wrapper_session_close(wrapper_url: &str) -> Result<(), String> {
    let (status, body) = session_request(
        wrapper_url,
        reqwest::Method::POST,
        "/session/close",
        None,
        10,
    )
    .await?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(map_session_reply(status, &body, SessionStep::Login)
            .message
            .unwrap_or_else(|| "The wrapper could not sign out.".into()))
    }
}

/// The 1.0.0 wrapper's sign-in state for the Settings screen: one of
/// `authenticated`, `logged_out`, `awaiting_code` (busy, and a sign-in is
/// waiting for its code), `busy` or `other`.
///
/// **Read-only on purpose.** It never asks the wrapper to restore a saved
/// sign-in, because the Settings screen reads it straight after "Sign out"
/// and a restore would undo that. Only the pre-download check
/// ([`check_wrapper_session`]) may restore (`docs/decisions/D-007`, issue #1459).
pub async fn wrapper_session_state(wrapper_url: &str) -> Result<String, String> {
    let safe_url = crate::services::download_queue::redact_url_query(wrapper_url);
    let base = wrapper_url.trim_end_matches('/');
    let client = wrapper_check_client()
        .ok_or_else(|| "MeedyaDL could not start a web request.".to_string())?;
    match read_wrapper_session(&client, base).await {
        SessionReply::Busy => match pending_challenge_id(wrapper_url).await {
            Ok(Some(_)) => Ok("awaiting_code".into()),
            _ => Ok("busy".into()),
        },
        SessionReply::Failed(why) => Err(format!(
            "Could not ask the wrapper at {safe_url} whether it is signed in: {why}."
        )),
        SessionReply::State(WrapperSessionState::Authenticated) => Ok("authenticated".into()),
        SessionReply::State(WrapperSessionState::LoggedOut) => Ok("logged_out".into()),
        SessionReply::State(WrapperSessionState::Other) => Ok("other".into()),
    }
}

// ============================================================
// Output Path Writability Check
// ============================================================

/// Verifies that the resolved output directory exists and is writable.
///
/// This catches common issues before the download starts:
/// - Cloud storage mount disconnected (CloudMounter, rclone, SSHFS)
/// - Disk full or quota exceeded
/// - Permissions changed since settings were saved
/// - Network drive unreachable
///
/// Uses `tokio::task::spawn_blocking` + `tokio::time::timeout(5s)` to avoid
/// blocking the async runtime on unresponsive mounts (e.g., disconnected
/// CloudMounter volumes where file operations block for minutes before
/// returning ETIMEDOUT).
///
/// # Arguments
/// * `output_path` - The resolved output directory path
///
/// # Returns
/// - `None` if the directory is writable
/// - `Some(PreflightWarning)` if any issue is detected
pub async fn check_output_path(output_path: &str) -> Option<PreflightWarning> {
    // A folder MeedyaDL refuses is reported by name before anything is
    // touched: no test file is written there (#1419).
    if let Some(message) = crate::services::config_service::download_folder_refusal(output_path) {
        return Some(PreflightWarning {
            check: PreflightCheck::OutputPath,
            message,
        });
    }
    let path_owned = output_path.to_string();

    let probe_result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::task::spawn_blocking(move || probe_output_directory(&path_owned)),
    )
    .await;

    match probe_result {
        Ok(Ok(warning)) => warning, // Probe completed — None = writable, Some = issue
        Ok(Err(e)) => Some(PreflightWarning {
            check: PreflightCheck::OutputPath,
            message: format!("Output path check failed unexpectedly: {e}"),
        }),
        Err(_) => {
            // Timeout — likely an unresponsive network mount
            Some(PreflightWarning {
                check: PreflightCheck::OutputPath,
                message: format!(
                    "Output directory timed out (5s) — the path may be a \
                     disconnected cloud mount or unresponsive network drive: {output_path}"
                ),
            })
        }
    }
}

/// Synchronous filesystem probe for output directory writability.
///
/// Called from `check_output_path()` via `spawn_blocking()` to avoid
/// blocking the async runtime on potentially slow filesystem operations.
fn probe_output_directory(path: &str) -> Option<PreflightWarning> {
    let dir = std::path::Path::new(path);

    // Step 1: Check if the directory exists. If not, check if the parent
    // exists (the directory may be created on first download by GAMDL).
    if !dir.exists() {
        if let Some(parent) = dir.parent() {
            if !parent.exists() {
                return Some(PreflightWarning {
                    check: PreflightCheck::OutputPath,
                    message: format!(
                        "Output directory does not exist and its parent is also \
                         missing: {path}"
                    ),
                });
            }
            // Parent exists but target dir doesn't — GAMDL will create it.
            // Probe the parent instead.
            return probe_write_access(parent, path);
        }
        return Some(PreflightWarning {
            check: PreflightCheck::OutputPath,
            message: format!("Output directory does not exist: {path}"),
        });
    }

    // Step 2: Directory exists — verify it's actually a directory
    if !dir.is_dir() {
        return Some(PreflightWarning {
            check: PreflightCheck::OutputPath,
            message: format!("Output path exists but is not a directory: {path}"),
        });
    }

    // Step 3: Probe write access
    probe_write_access(dir, path)
}

/// Attempts to create and immediately delete a temporary probe file
/// to verify write access to the directory.
///
/// OS-specific error detection:
/// - `PermissionDenied` → explicit "not writable (permission denied)" message
/// - `ENOSPC` (errno 28) → "full disk"
/// - `EROFS` (errno 30) → "read-only file system" (macOS)
/// - `ETIMEDOUT` (errno 60) → "disconnected cloud mount" (macOS CloudMounter)
/// - `ESTALE` (errno 116) → "stale NFS handle" (Linux)
fn probe_write_access(dir: &std::path::Path, display_path: &str) -> Option<PreflightWarning> {
    let probe_file = dir.join(".meedyadl_write_probe");
    match std::fs::write(&probe_file, b"probe") {
        Ok(()) => {
            // Write succeeded — clean up the probe file
            let _ = std::fs::remove_file(&probe_file);

            // Check available disk space (warn if < 500 MB)
            if let Ok(available) = fs2::available_space(dir) {
                let available_mb = available / (1024 * 1024);
                if available_mb < 500 {
                    let available_display = if available_mb < 1024 {
                        format!("{available_mb} MB")
                    } else {
                        format!("{:.1} GB", available_mb as f64 / 1024.0)
                    };
                    return Some(PreflightWarning {
                        check: PreflightCheck::OutputPath,
                        message: format!(
                            "Low disk space on output directory ({available_display} remaining): {display_path}. \
                             Downloads may fail if the disk fills up during a large album."
                        ),
                    });
                }
            }

            None
        }
        Err(e) => {
            let message = if e.kind() == std::io::ErrorKind::PermissionDenied {
                format!("Output directory is not writable (permission denied): {display_path}")
            } else if e.raw_os_error() == Some(28) {
                // ENOSPC on macOS/Linux
                format!("Output directory is on a full disk: {display_path}")
            } else if e.raw_os_error() == Some(30) {
                // EROFS: read-only file system (macOS)
                format!("Output directory is on a read-only file system: {display_path}")
            } else if e.raw_os_error() == Some(60) {
                // ETIMEDOUT on macOS (disconnected CloudMounter mount)
                format!(
                    "Output directory timed out — cloud storage mount may be \
                     disconnected: {display_path}"
                )
            } else if e.raw_os_error() == Some(116) {
                // ESTALE on Linux (NFS stale handle)
                format!(
                    "Output directory has a stale file handle — network mount may \
                     need remounting: {display_path}"
                )
            } else {
                format!("Output directory is not writable: {display_path} ({e})")
            };
            Some(PreflightWarning {
                check: PreflightCheck::OutputPath,
                message,
            })
        }
    }
}

// ============================================================
// Tests
// ============================================================

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_folder_with_a_parent_step_is_refused_by_name_and_nothing_is_written() {
        let base = std::env::temp_dir().join("meedyadl-1419-check");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let folder = format!("{}/sub/../out", base.display());
        let w = super::check_output_path(&folder).await.expect("refused");
        assert!(w.message.contains(&folder), "{}", w.message);
        // Nothing was created or written, not even the folder.
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }

    // ── The name a pre-flight check travels under (#1156) ──────────────
    //
    // Two events carry this value: one when a check fails, one when it
    // passes so the screen can take the message away. The screen matches
    // them by name, so the two must produce the SAME name.
    //
    // They did not. The failure event serialised the value, giving
    // "internet"; the pass event printed it, giving "Internet". Nothing
    // ever matched, so no pre-flight message has ever cleared itself — a
    // warning saying there is no internet stayed on screen after the
    // connection came back, for every check, always.
    //
    // These tests pin the serialised name, so the printed form can never
    // quietly become the one that is sent.

    #[test]
    fn a_preflight_check_serialises_to_its_lower_case_name() {
        let cases = [
            (PreflightCheck::Internet, "internet"),
            (PreflightCheck::Cookies, "cookies"),
            (PreflightCheck::Wrapper, "wrapper"),
            (PreflightCheck::WrapperM3u8, "wrapper_m3u8"),
        ];
        for (check, expected) in cases {
            let wire = serde_json::to_value(&check).expect("check should serialise");
            assert_eq!(
                wire,
                serde_json::Value::String(expected.to_string()),
                "{check:?} serialises to {wire} — the screen keys its messages on this name"
            );
        }
    }

    #[test]
    fn the_printed_name_is_not_the_serialised_one() {
        // Guards the reasoning rather than the code. If these ever became
        // the same, the bug above would be impossible and this test would
        // say so — rather than leaving someone to wonder why the fix
        // insisted on serialising.
        let printed = format!("{:?}", PreflightCheck::Internet);
        let sent = serde_json::to_value(PreflightCheck::Internet).unwrap();
        assert_ne!(
            serde_json::Value::String(printed.clone()),
            sent,
            "printing and serialising now agree — the distinction this guards may be gone"
        );
        assert_eq!(printed, "Internet");
    }

    use super::*;

    #[test]
    fn probe_existing_writable_directory() {
        let dir = std::env::temp_dir();
        let result = probe_output_directory(dir.to_str().unwrap());
        assert!(result.is_none(), "Temp dir should be writable");
    }

    #[test]
    fn probe_nonexistent_directory_with_valid_parent() {
        // Use a unique name (PID) to avoid collisions with concurrent test runs
        // and clean up any stale directory from a previous run.
        let unique_name = format!("meedyadl_test_nonexistent_{}", std::process::id());
        let path = std::env::temp_dir().join(unique_name);
        let _ = std::fs::remove_dir_all(&path);
        let result = probe_output_directory(path.to_str().unwrap());
        // Parent (/tmp or equivalent) exists, so the probe should succeed on the parent.
        // On some CI runners the temp dir may have restricted write permissions —
        // in that case the function correctly returns a warning, so we only assert
        // that no "does not exist" warning is returned (the parent DOES exist).
        if let Some(ref warning) = result {
            assert!(
                !warning.message.contains("does not exist"),
                "Parent exists, so should not report 'does not exist': {}",
                warning.message
            );
        }
    }

    #[test]
    fn probe_nonexistent_directory_with_missing_parent() {
        let result = probe_output_directory("/nonexistent/deeply/nested/path");
        assert!(result.is_some());
        let warning = result.unwrap();
        assert!(matches!(warning.check, PreflightCheck::OutputPath));
        assert!(warning.message.contains("does not exist"));
    }

    #[test]
    fn probe_file_instead_of_directory() {
        // Create a temp file, then probe it as if it were a directory
        let file = std::env::temp_dir().join("meedyadl_test_probe_file");
        std::fs::write(&file, b"test").unwrap();
        let result = probe_output_directory(file.to_str().unwrap());
        std::fs::remove_file(&file).unwrap();
        assert!(result.is_some());
        assert!(result.unwrap().message.contains("not a directory"));
    }

    // ----------------------------------------------------------
    // A1: service-aware Tier 2 probe selection
    // ----------------------------------------------------------
    //
    // `tier2_probe_endpoint` is pure (no network I/O) so it's fully unit
    // testable, unlike `check_internet_connectivity` itself which needs a
    // live network. These tests pin (a) the byte-identical default/Apple
    // Music behaviour required by A1, and (b) the new Spotify branch.

    use crate::models::media_service::MediaServiceId;

    #[test]
    fn tier2_probe_defaults_to_apple_music_for_none() {
        assert_eq!(
            tier2_probe_endpoint(None),
            ("Apple Music API", "https://amp-api.music.apple.com/")
        );
    }

    #[test]
    fn tier2_probe_apple_music_matches_pre_a1_hardcoded_endpoint() {
        assert_eq!(
            tier2_probe_endpoint(Some(MediaServiceId::AppleMusic)),
            ("Apple Music API", "https://amp-api.music.apple.com/")
        );
    }

    #[test]
    fn tier2_probe_spotify_uses_spotify_api() {
        assert_eq!(
            tier2_probe_endpoint(Some(MediaServiceId::Spotify)),
            ("Spotify API", "https://api.spotify.com/")
        );
    }

    #[test]
    fn tier2_probe_falls_back_to_apple_music_for_services_without_a_dedicated_probe() {
        // YouTube Music / YouTube / BBC iPlayer are planned milestones with
        // no shipped engine to probe yet — fall back to the pre-A1 default
        // rather than guessing at a non-existent endpoint.
        for service in [
            MediaServiceId::YouTubeMusic,
            MediaServiceId::YouTube,
            MediaServiceId::BBCiPlayer,
        ] {
            assert_eq!(
                tier2_probe_endpoint(Some(service)),
                ("Apple Music API", "https://amp-api.music.apple.com/"),
                "{service:?} should fall back to the Apple Music probe"
            );
        }
    }

    // ----------------------------------------------------------
    // No sign-in token in a wrapper-v2 message (#1215, finding 3)
    // ----------------------------------------------------------
    //
    // The wrapper-v2 address can carry a sign-in token, in its query
    // string or as a name and password in front of the host. These
    // messages are written to the activity log file on disk, so the token
    // must never appear in one. The wrapper-v1 message had been fixed;
    // every wrapper-v2 one still printed the address as typed, and some
    // added the web library's error text, which repeats the full address.
    //
    // These talk to a tiny web server on this machine rather than to a
    // stand-in, so they exercise the real messages built from the real
    // library's errors.

    /// Every secret part of the address used below.
    const SECRETS: [&str; 3] = ["SECRET123", "hunter2", "someone"];

    /// A wrapper address that carries a token both ways, pointing at a
    /// port on this machine.
    fn address_with_a_token(port: u16) -> String {
        format!("http://someone:hunter2@127.0.0.1:{port}/?token=SECRET123")
    }

    fn assert_no_secret(message: &str) {
        for secret in SECRETS {
            assert!(
                !message.contains(secret),
                "`{secret}` leaked into a message that is written to disk: {message}"
            );
        }
        // Still useful: somebody reading it can tell which machine it meant.
        assert!(
            message.contains("127.0.0.1"),
            "the cleaned message should still say where it looked: {message}"
        );
    }

    /// A port on this machine with nothing listening on it.
    async fn a_closed_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
        // The listener is dropped here, closing the port again.
    }

    /// Starts a web server on this machine that gives every request the
    /// same `status` line and JSON `body`, and returns its port.
    async fn a_server_answering(status: &str, body: &str) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let response = response.clone();
                tokio::spawn(async move {
                    let mut request = [0u8; 4096];
                    let _ = socket.read(&mut request).await;
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn the_web_librarys_error_is_cleaned_of_the_address() {
        let url = address_with_a_token(a_closed_port().await);
        let err = reqwest::Client::new()
            .get(&url)
            .send()
            .await
            .expect_err("nothing is listening, so this must fail");

        // The demonstration: left alone, the library's own words carry
        // the token. If this ever stops being true, the cleaning below is
        // still harmless, but this test would no longer be showing a leak.
        let raw = err.to_string();
        assert!(
            raw.contains("SECRET123"),
            "expected the raw error to repeat the address: {raw}"
        );

        let cleaned = http_error_for_message(err);
        for secret in SECRETS {
            assert!(
                !cleaned.contains(secret),
                "`{secret}` survived cleaning: {cleaned}"
            );
        }
    }

    #[tokio::test]
    async fn wrapper_v2_not_running_says_so_without_the_token() {
        let url = address_with_a_token(a_closed_port().await);
        let warning = check_wrapper_v2_health(&url)
            .await
            .expect("nothing is listening, so the check must warn");
        assert!(
            warning.message.contains("unreachable"),
            "{}",
            warning.message
        );
        assert_no_secret(&warning.message);
    }

    #[tokio::test]
    async fn wrapper_v2_answering_with_an_error_says_so_without_the_token() {
        let port = a_server_answering("500 Internal Server Error", "").await;
        let warning = check_wrapper_v2_health(&address_with_a_token(port))
            .await
            .expect("a 500 answer must warn");
        assert!(warning.message.contains("500"), "{}", warning.message);
        assert_no_secret(&warning.message);
    }

    #[tokio::test]
    async fn wrapper_v2_sign_in_state_that_cannot_be_read_says_so_without_the_token() {
        let url = address_with_a_token(a_closed_port().await);
        let warning = check_wrapper_v2_auth(&url)
            .await
            .expect("nothing is listening, so the check must warn");
        assert!(
            warning.message.contains("Could not query"),
            "{}",
            warning.message
        );
        assert_no_secret(&warning.message);
    }

    #[tokio::test]
    async fn wrapper_v2_signed_out_says_so_without_the_token() {
        // No `version` in the answer, on purpose: the version warning
        // depends on which GAMDL this machine has, and leaving it out
        // keeps that branch from firing whatever another test set.
        let port = a_server_answering("200 OK", r#"{"auth":{"state":"logged_out"}}"#).await;
        let warning = check_wrapper_v2_auth(&address_with_a_token(port))
            .await
            .expect("a signed-out wrapper must warn");
        assert!(
            warning.message.contains("not signed in"),
            "{}",
            warning.message
        );
        assert_no_secret(&warning.message);
    }

    #[tokio::test]
    async fn wrapper_v2_not_ready_to_play_says_so_without_the_token() {
        let port = a_server_answering(
            "200 OK",
            r#"{"auth":{"state":"authenticated"},"runtime":{"playback_ready":false}}"#,
        )
        .await;
        let warning = check_wrapper_v2_auth(&address_with_a_token(port))
            .await
            .expect("a wrapper that cannot play yet must warn");
        assert!(warning.message.contains("not ready"), "{}", warning.message);
        assert_no_secret(&warning.message);
    }

    #[tokio::test]
    async fn wrapper_v2_sign_in_and_sign_out_errors_carry_no_token() {
        // These go to the Settings screen rather than the log, but the
        // rule is the same everywhere a wrapper address is described.
        let url = address_with_a_token(a_closed_port().await);

        let signed_in = wrapper_v2_login(&url, "apple-id", "not-a-real-password").await;
        let message = signed_in
            .message
            .expect("an unreachable wrapper must explain itself");
        for secret in SECRETS {
            assert!(!message.contains(secret), "`{secret}` leaked: {message}");
        }

        let signed_out = wrapper_v2_logout(&url)
            .await
            .expect_err("nothing is listening, so sign-out must fail");
        assert_no_secret(&signed_out);
    }

    // ----------------------------------------------------------
    // Wrapper v2 1.0.0 checks (GAMDL 4.1 and newer)
    // ----------------------------------------------------------

    /// A made-up sign-in value for the tests, new on every run, so that no
    /// fixed password sits in the source for the code scanner to report.
    fn made_up_password() -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }

    /// A wrapper address with a name and password in front of the host (the
    /// checks add paths such as `/info` after it, so no query string here).
    fn address_with_userinfo(port: u16) -> String {
        format!("http://someone:hunter2@127.0.0.1:{port}")
    }

    fn assert_no_userinfo(message: &str) {
        // The failure names the value by position, so that the test never
        // prints it by itself.
        for (position, hidden) in ["someone", "hunter2"].iter().enumerate() {
            assert!(
                !message.contains(hidden),
                "hidden value {position} leaked: {message}"
            );
        }
    }

    /// What GAMDL 4.1.0 and 4.1.1 ask for.
    fn exactly_1_0_0() -> WrapperRequirement {
        WrapperRequirement::Exact("1.0.0".to_string())
    }

    /// What a good Wrapper v2 1.0.0 answers to `/info` (shape read from the
    /// wrapper's own source), with an extra field to prove extras are ignored.
    fn good_info() -> serde_json::Value {
        serde_json::json!({
            "version": "1.0.0", "protocol_version": 1,
            "context_format": "temari",
            "profile": "apple-music-1109-arm64-v8a",
            "architecture": "arm64-v8a", "linux_architecture": "aarch64",
            "context_supported": true,
            "features": ["session", "two_factor"],
            "decryption": "client_side"
        })
    }

    #[test]
    fn a_good_info_answer_passes_and_extra_fields_are_ignored() {
        assert_eq!(judge_wrapper_info(&good_info(), &exactly_1_0_0()), Ok(()));
        let mut x86 = good_info();
        x86["architecture"] = "x86_64".into();
        x86["profile"] = "apple-music-1109-x86_64".into();
        assert_eq!(judge_wrapper_info(&x86, &exactly_1_0_0()), Ok(()));
    }

    #[test]
    fn every_wrong_info_field_is_refused_in_turn() {
        let mutate = |key: &str, value: serde_json::Value| {
            let mut v = good_info();
            v[key] = value;
            judge_wrapper_info(&v, &exactly_1_0_0())
        };
        assert_eq!(
            mutate("version", "0.0.2".into()),
            Err(WrapperInfoProblem::Version("0.0.2".into()))
        );
        assert!(matches!(
            mutate("protocol_version", 2.into()),
            Err(WrapperInfoProblem::Protocol(p)) if p == "2"
        ));
        // The number sent as text is refused, as GAMDL refuses it.
        assert!(matches!(
            mutate("protocol_version", "1".into()),
            Err(WrapperInfoProblem::Protocol(_))
        ));
        assert!(matches!(
            mutate("protocol_version", serde_json::json!(1.0)),
            Err(WrapperInfoProblem::Protocol(_))
        ));
        assert!(matches!(
            mutate("protocol_version", true.into()),
            Err(WrapperInfoProblem::Protocol(_))
        ));
        assert!(matches!(
            mutate("architecture", "riscv".into()),
            Err(WrapperInfoProblem::Architecture(a)) if a == "riscv"
        ));
        assert!(matches!(
            mutate("profile", "apple-music-1109-x86_64".into()),
            Err(WrapperInfoProblem::Profile { .. })
        ));
        assert_eq!(
            mutate("context_supported", false.into()),
            Err(WrapperInfoProblem::ContextUnsupported)
        );
        // Must be the real boolean, not the text "true".
        assert_eq!(
            mutate("context_supported", "true".into()),
            Err(WrapperInfoProblem::ContextUnsupported)
        );
        assert!(matches!(
            mutate("context_format", "other".into()),
            Err(WrapperInfoProblem::ContextFormat(_))
        ));
        assert!(matches!(
            mutate("decryption", "server_side".into()),
            Err(WrapperInfoProblem::Decryption(_))
        ));
        // A missing field is refused too.
        let mut v = good_info();
        v.as_object_mut().unwrap().remove("decryption");
        assert!(judge_wrapper_info(&v, &exactly_1_0_0()).is_err());
        assert_eq!(
            judge_wrapper_info(&serde_json::json!([1]), &exactly_1_0_0()),
            Err(WrapperInfoProblem::NotAnObject)
        );
    }

    #[test]
    fn a_reported_value_that_is_long_or_odd_is_not_echoed() {
        let mut v = good_info();
        v["version"] = "hello <script>alert(1)</script>".into();
        let Err(WrapperInfoProblem::Version(shown)) = judge_wrapper_info(&v, &exactly_1_0_0())
        else {
            panic!("expected a version problem");
        };
        assert_eq!(shown, "missing or invalid");
        v["version"] = "x".repeat(200).into();
        assert_eq!(
            judge_wrapper_info(&v, &exactly_1_0_0()),
            Err(WrapperInfoProblem::Version("missing or invalid".into()))
        );
    }

    #[test]
    fn the_sentences_are_plain_and_name_the_cleaned_address_only() {
        let problems = [
            WrapperInfoProblem::NotAnObject,
            WrapperInfoProblem::Version("0.0.2".into()),
            WrapperInfoProblem::Protocol("2".into()),
            WrapperInfoProblem::Architecture("riscv".into()),
            WrapperInfoProblem::Profile {
                reported: "a".into(),
                expected: "b".into(),
            },
            WrapperInfoProblem::ContextUnsupported,
            WrapperInfoProblem::ContextFormat("x".into()),
            WrapperInfoProblem::Decryption("y".into()),
        ];
        for p in problems {
            let p = &p;
            let text = p.plain_sentence("http://127.0.0.1:8080/", &exactly_1_0_0());
            assert!(text.contains("http://127.0.0.1:8080/"), "{text}");
            if !matches!(p, WrapperInfoProblem::Profile { .. }) {
                assert!(text.contains("1.0.0"), "{text}");
            }
        }
        let version = WrapperInfoProblem::Version("0.0.2".into())
            .plain_sentence("http://127.0.0.1:8080/", &exactly_1_0_0());
        assert!(version.contains("version 0.0.2"), "{version}");
    }

    #[test]
    fn a_missing_info_page_says_the_wrapper_is_older() {
        let text = info_fetch_problem(&WrapperInfoFetch::NotFound, "http://h/", &exactly_1_0_0())
            .expect("a 404 must be reported");
        assert!(text.contains("older"), "{text}");
        assert!(info_fetch_problem(
            &WrapperInfoFetch::Answer(good_info()),
            "http://h/",
            &exactly_1_0_0()
        )
        .is_none());
    }

    #[test]
    fn gamdl_4_1_2_takes_a_newer_1x_wrapper_and_refuses_2_0() {
        let any = WrapperRequirement::StableOneX;
        let mut info = good_info();
        for version in ["1.0.0", "1.0.1", "1.4.0"] {
            info["version"] = version.into();
            assert_eq!(judge_wrapper_info(&info, &any), Ok(()), "{version}");
        }
        for version in ["2.0.0", "0.0.2", "1.0.1-rc.1", " 1.0.1"] {
            info["version"] = version.into();
            assert!(
                matches!(
                    judge_wrapper_info(&info, &any),
                    Err(WrapperInfoProblem::Version(_))
                ),
                "{version}"
            );
        }
        let text = WrapperInfoProblem::Version("2.0.0".into()).plain_sentence("http://h/", &any);
        assert!(text.contains("1.0.0 or a newer 1.x release"), "{text}");
        assert!(!text.contains("Update GAMDL"), "{text}");
    }

    #[test]
    fn gamdl_4_1_1_refuses_a_newer_1x_wrapper_and_names_the_gamdl_that_takes_it() {
        let mut info = good_info();
        info["version"] = "1.0.1".into();
        let text = info_fetch_problem(
            &WrapperInfoFetch::Answer(info),
            "http://h/",
            &exactly_1_0_0(),
        )
        .expect("1.0.1 must be refused");
        assert!(text.contains("is version 1.0.1"), "{text}");
        assert!(text.contains("Update GAMDL to 4.1.2 or newer"), "{text}");
        assert!(text.contains("go back to Wrapper v2 1.0.0"), "{text}");
        // A wrapper no newer GAMDL would take gets the ordinary advice, and
        // so does an older GAMDL line meeting a 1.x wrapper.
        for (version, required) in [
            ("2.0.0", exactly_1_0_0()),
            ("0.0.2", exactly_1_0_0()),
            ("1.0.1-rc.1", exactly_1_0_0()),
            ("1.0.1", WrapperRequirement::Exact("0.0.2".to_string())),
        ] {
            let text =
                WrapperInfoProblem::Version(version.into()).plain_sentence("http://h/", &required);
            assert!(!text.contains("4.1.2"), "{version}: {text}");
            assert!(text.contains("Update the wrapper to"), "{version}: {text}");
        }
    }

    #[test]
    fn session_state_words_are_read_exactly() {
        use serde_json::json;
        assert_eq!(
            parse_session_state(&json!({"state":"authenticated","storefront":"us"})),
            WrapperSessionState::Authenticated
        );
        assert_eq!(
            parse_session_state(&json!({"state":"logged_out"})),
            WrapperSessionState::LoggedOut
        );
        assert_eq!(
            parse_session_state(&json!({"state":"Authenticated"})),
            WrapperSessionState::Other
        );
        assert_eq!(parse_session_state(&json!({})), WrapperSessionState::Other);
    }

    #[test]
    fn each_era_runs_only_its_own_checks() {
        use crate::services::gamdl_capabilities::WrapperEra as E;
        // Wrapper off: nothing at all.
        assert_eq!(
            checks_for_era(false, Some(E::V2Session), true, true),
            EraChecks::default()
        );
        // The original wrapper (and an unknown version, as before).
        for era in [None, Some(E::V1)] {
            let c = checks_for_era(true, era, true, false);
            assert!(c.v1_account && c.v1_m3u8 && c.decrypt_probe);
            assert!(!c.v2_health && !c.v2_me_auth && !c.v2_session);
        }
        assert!(!checks_for_era(true, Some(E::V1), false, false).v1_m3u8);
        // 0.0.1: health and /me, no decryption port.
        let c = checks_for_era(true, Some(E::V2Http), true, false);
        assert!(c.v2_health && c.v2_me_auth && !c.decrypt_probe && !c.v2_session);
        // 0.0.2: also the decryption port.
        let c = checks_for_era(true, Some(E::V2Socket), true, true);
        assert!(c.v2_health && c.v2_me_auth && c.decrypt_probe && !c.v2_session);
        // 1.0.0: health and the session checks, and NO decryption port.
        let c = checks_for_era(true, Some(E::V2Session), true, true);
        assert!(c.v2_health && c.v2_session);
        assert!(!c.decrypt_probe, "no decryption port probe on GAMDL 4.1");
        assert!(!c.v2_me_auth && !c.v1_account && !c.v1_m3u8);
    }

    /// A web server on this machine that answers by request line, e.g.
    /// `("GET /info", "200 OK", body)`. A request line it has no entry for
    /// gets HTTP 404.
    async fn a_routed_server(routes: Vec<(&'static str, &'static str, String)>) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes = std::sync::Arc::new(routes);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    let mut parts = text.split_whitespace();
                    let key = format!(
                        "{} {}",
                        parts.next().unwrap_or(""),
                        parts.next().unwrap_or("")
                    );
                    let (status, body) = routes
                        .iter()
                        .find(|(k, _, _)| *k == key)
                        .map(|(_, s, b)| (*s, b.clone()))
                        .unwrap_or(("404 Not Found", String::new()));
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        port
    }

    /// What a scripted stand-in saw: the request line (`GET /session`) and
    /// the request body.
    type SeenRequests = std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>;

    /// A stand-in that decides each answer from the request line and body, and
    /// records every request. The handler returns `(status line, extra
    /// header lines, body)`.
    async fn a_scripted_server<F>(handler: F) -> (u16, SeenRequests)
    where
        F: Fn(&str, &str) -> (String, Vec<String>, String) + Send + Sync + 'static,
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen: SeenRequests = Default::default();
        let handler = std::sync::Arc::new(handler);
        let seen_for_task = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let handler = handler.clone();
                let seen = seen_for_task.clone();
                tokio::spawn(async move {
                    let mut data: Vec<u8> = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        data.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&data).to_string();
                        if let Some(at) = text.find("\r\n\r\n") {
                            let length = text[..at]
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if text.len() >= at + 4 + length {
                                break;
                            }
                        }
                    }
                    let text = String::from_utf8_lossy(&data).to_string();
                    let mut parts = text.split_whitespace();
                    let key = format!(
                        "{} {}",
                        parts.next().unwrap_or(""),
                        parts.next().unwrap_or("")
                    );
                    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                    seen.lock().unwrap().push((key.clone(), body.clone()));
                    let (status, headers, reply) = handler(&key, &body);
                    let extra: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (port, seen)
    }

    // ── Test Connection judges the wrapper (#1468) ──────────────────────

    /// A stand-in wrapper answering `/info` and `/me` with the given JSON
    /// (`None` = no such page), and 404 to everything else.
    async fn a_wrapper_with(info: Option<String>, me: Option<String>) -> (u16, SeenRequests) {
        a_scripted_server(move |key, _| {
            let body = match key {
                "GET /info" => info.clone(),
                "GET /me" => me.clone(),
                _ => None,
            };
            match body {
                Some(b) => ("200 OK".into(), vec![], b),
                None => ("404 Not Found".into(), vec![], String::new()),
            }
        })
        .await
    }

    async fn test_connection(
        port: u16,
        gamdl: Option<&str>,
    ) -> crate::commands::settings::WrapperTestResult {
        crate::commands::settings::test_wrapper_connection_for(address_with_userinfo(port), gamdl)
            .await
            .expect("a local address is tested")
    }

    fn me_answer(version: &str) -> String {
        format!(r#"{{"auth":{{"state":"logged_out"}},"version":"{version}"}}"#)
    }

    #[tokio::test]
    async fn test_connection_judges_the_wrapper_against_the_installed_gamdl() {
        use crate::commands::settings::WrapperVerdict::{self, *};
        let new = || Some(good_info().to_string());
        let old = |v: &str| Some(me_answer(v));
        // (what the wrapper answers, installed GAMDL, verdict)
        type Case = (
            Option<String>,
            Option<String>,
            Option<&'static str>,
            WrapperVerdict,
        );
        let cases: Vec<Case> = vec![
            // A 1.0.0 wrapper answers 404 at the top address and still suits 4.1.
            (new(), None, Some("4.1.2"), Compatible),
            // An older 0.0.2 wrapper does not suit 4.1.
            (None, old("0.0.2"), Some("4.1.2"), Incompatible),
            (None, old("0.0.2"), Some("4.0.2"), Compatible),
            (None, old("0.0.1"), Some("4.0.2"), Incompatible),
            (new(), None, Some("4.0.2"), Incompatible),
            (None, None, Some("4.0.2"), Incompatible),
            (None, old("0.0.1"), Some("3.8.1"), Compatible),
            (None, old("0.0.2"), Some("3.8.1"), Unchecked),
            (new(), None, Some("3.9.1"), Incompatible),
            // The original wrapper reports no version.
            (None, None, Some("3.5.2"), Unchecked),
            (new(), None, Some("3.5.2"), Incompatible),
            (new(), None, None, Unchecked),
        ];
        for (info, me, gamdl, expected) in cases {
            let label = format!("info {} me {me:?} gamdl {gamdl:?}", info.is_some());
            let (port, seen) = a_wrapper_with(info, me).await;
            let result = test_connection(port, gamdl).await;
            assert!(result.reachable, "{label}");
            assert_eq!(result.compatibility, Some(expected), "{label}");
            assert_eq!(
                result.compatibility_message.is_none(),
                expected == Compatible,
                "{label}"
            );
            if let Some(message) = &result.compatibility_message {
                assert_no_userinfo(message);
            }
            // It only reads, and never touches any sign-in route.
            for (key, _) in seen.lock().unwrap().iter() {
                assert!(
                    matches!(key.as_str(), "GET /" | "GET /info" | "GET /me"),
                    "{label}: {key}"
                );
            }
        }
    }

    fn count_seen(seen: &SeenRequests, key: &str) -> usize {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k == key)
            .count()
    }

    #[tokio::test]
    async fn a_signed_in_wrapper_passes_the_session_check() {
        let port = a_routed_server(vec![
            ("GET /info", "200 OK", good_info().to_string()),
            (
                "GET /session",
                "200 OK",
                r#"{"state":"authenticated"}"#.into(),
            ),
        ])
        .await;
        assert!(
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_busy_wrapper_is_never_reported() {
        let port = a_routed_server(vec![
            ("GET /info", "200 OK", good_info().to_string()),
            ("GET /session", "503 Service Unavailable", String::new()),
        ])
        .await;
        assert!(
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .is_none(),
            "a busy wrapper (503) must not produce a warning"
        );
    }

    #[tokio::test]
    async fn a_signed_out_wrapper_with_nothing_to_restore_is_reported() {
        // A signed-out wrapper whose restore finds nothing saved (404) is
        // reported, naming where to sign in and no secrets.
        let port = a_routed_server(vec![
            ("GET /info", "200 OK", good_info().to_string()),
            ("GET /session", "200 OK", r#"{"state":"logged_out"}"#.into()),
        ])
        .await;
        let warning =
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .expect("signed out with nothing to restore must warn");
        assert!(
            warning.message.contains("not signed in"),
            "{}",
            warning.message
        );
        assert!(warning.message.contains("Settings > Advanced > Wrapper"));
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn a_signed_out_wrapper_that_restores_itself_passes() {
        // The stand-in says signed out until the restore request arrives,
        // then says signed in. Without the restore call this must warn.
        let restored = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = restored.clone();
        let info = good_info().to_string();
        let (port, seen) = a_scripted_server(move |key, _| match key {
            "GET /info" => ("200 OK".into(), vec![], info.clone()),
            "POST /session/restore" => {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                (
                    "200 OK".into(),
                    vec![],
                    r#"{"state":"authenticated"}"#.into(),
                )
            }
            "GET /session" => {
                let state = if flag.load(std::sync::atomic::Ordering::SeqCst) {
                    "authenticated"
                } else {
                    "logged_out"
                };
                ("200 OK".into(), vec![], format!(r#"{{"state":"{state}"}}"#))
            }
            _ => ("404 Not Found".into(), vec![], String::new()),
        })
        .await;
        assert!(
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .is_none()
        );
        assert_eq!(count_seen(&seen, "POST /session/restore"), 1);
    }

    #[tokio::test]
    async fn a_busy_wrapper_waiting_for_a_code_says_so() {
        let info = good_info().to_string();
        let port = a_routed_server(vec![
            ("GET /info", "200 OK", info),
            ("GET /session", "503 Service Unavailable", String::new()),
            (
                "GET /session/challenge",
                "202 Accepted",
                r#"{"status":"challenge","kind":"two_factor","challenge_id":"cid-9"}"#.into(),
            ),
        ])
        .await;
        let warning =
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .expect("a waiting sign-in code must be reported");
        assert!(
            warning.message.contains("sign-in code is waiting"),
            "{}",
            warning.message
        );
        assert!(warning.message.contains("Settings > Advanced > Wrapper"));
        assert!(!warning.message.contains("cid-9"));
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn a_redirect_is_never_followed_and_the_password_goes_nowhere_else() {
        // Stand-in B is "elsewhere"; stand-in A answers 307 pointing at B.
        let (port_b, seen_b) = a_scripted_server(|_, _| {
            (
                "200 OK".into(),
                vec![],
                r#"{"state":"authenticated"}"#.into(),
            )
        })
        .await;
        let target = format!("http://127.0.0.1:{port_b}/session/login");
        let (port_a, seen_a) = a_scripted_server(move |_, _| {
            (
                "307 Temporary Redirect".into(),
                vec![format!("Location: {target}")],
                String::new(),
            )
        })
        .await;
        let url = format!("http://127.0.0.1:{port_a}");
        let login = wrapper_session_login(&url, "me@example.com", &made_up_password()).await;
        assert_eq!(login.status, "error");
        let _ = wrapper_session_submit_code(&url, "123456").await;
        let _ = wrapper_session_close(&url).await;
        assert!(matches!(
            fetch_wrapper_info(&url).await,
            WrapperInfoFetch::Status(307)
        ));
        let _ = wrapper_session_state(&url).await;
        let _ = check_wrapper_session_requiring(&url, &exactly_1_0_0()).await;
        assert!(count_seen(&seen_a, "POST /session/login") >= 1);
        assert!(
            seen_b.lock().unwrap().is_empty(),
            "a redirect target received a request: {:?}",
            seen_b.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn an_oversized_reply_is_refused_in_plain_words() {
        let huge = format!(
            r#"{{"pad":"{}"}}"#,
            "x".repeat(MAX_WRAPPER_REPLY_BYTES + 10)
        );
        let port = a_server_answering("200 OK", &huge).await;
        let url = format!("http://127.0.0.1:{port}");
        assert!(matches!(
            fetch_wrapper_info(&url).await,
            WrapperInfoFetch::TooLarge
        ));
        let err = wrapper_session_state(&url).await.unwrap_err();
        assert!(err.contains("larger"), "{err}");
        let login = wrapper_session_login(&url, "a@b.c", &made_up_password()).await;
        assert_eq!(login.status, "error");
        assert!(login.message.unwrap().contains("larger"));
        // A normal-sized reply still works.
        let ok = a_server_answering("200 OK", r#"{"state":"authenticated"}"#).await;
        assert_eq!(
            wrapper_session_state(&format!("http://127.0.0.1:{ok}"))
                .await
                .unwrap(),
            "authenticated"
        );
    }

    #[tokio::test]
    async fn an_oversized_reply_with_no_stated_length_is_still_refused() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // The reply has no Content-Length: it is sent until the connection
        // closes, so only the running count while reading can stop it.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let _ = socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"pad\":\"")
                        .await;
                    let chunk = vec![b'x'; 8192];
                    for _ in 0..16 {
                        if socket.write_all(&chunk).await.is_err() {
                            return;
                        }
                    }
                    let _ = socket.write_all(b"\"}").await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        let url = format!("http://127.0.0.1:{port}");
        assert!(matches!(
            fetch_wrapper_info(&url).await,
            WrapperInfoFetch::TooLarge
        ));
        let err = fetch_wrapper_v2_me(&url).await.unwrap_err();
        assert!(err.contains("too large"), "{err}");
    }

    #[tokio::test]
    async fn the_older_wrapper_requests_never_follow_a_redirect() {
        let (port_b, seen_b) = a_scripted_server(|_, _| {
            (
                "200 OK".into(),
                vec![],
                r#"{"auth":{"state":"logged_out"}}"#.into(),
            )
        })
        .await;
        let target = format!("http://127.0.0.1:{port_b}/elsewhere");
        let (port_a, seen_a) = a_scripted_server(move |_, _| {
            (
                "307 Temporary Redirect".into(),
                vec![format!("Location: {target}")],
                String::new(),
            )
        })
        .await;
        let url = format!("http://127.0.0.1:{port_a}");
        // The 0.0.x sign-in requests carry the Apple password.
        let login = wrapper_v2_login(&url, "me@example.com", &made_up_password()).await;
        assert_eq!(login.status, "error");
        let code = wrapper_v2_submit_2fa(&url, "123456").await;
        assert_eq!(code.status, "error");
        // The three old-era checks.
        let _ = check_wrapper_health(&url).await;
        let _ = check_wrapper_v2_health(&url).await;
        assert!(fetch_wrapper_v2_me(&url).await.is_err());
        assert!(!seen_a.lock().unwrap().is_empty());
        assert!(
            seen_b.lock().unwrap().is_empty(),
            "a redirect target received a request: {:?}",
            seen_b.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn the_session_check_as_a_whole_has_a_time_limit_and_a_calm_message() {
        // The wrapper accepts the connection and never answers.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        let url = format!("http://127.0.0.1:{port}");
        let started = std::time::Instant::now();
        let warning = check_wrapper_session_requiring(&url, &exactly_1_0_0())
            .await
            .expect("a silent wrapper must give a message");
        assert!(started.elapsed().as_secs() <= WRAPPER_CHECK_TOTAL_SECS + 2);
        assert!(
            warning.message.contains("taking a long time")
                || warning.message.contains("did not answer"),
            "{}",
            warning.message
        );
    }

    #[tokio::test]
    async fn a_busy_restore_is_silent() {
        let port = a_routed_server(vec![
            ("GET /info", "200 OK", good_info().to_string()),
            ("GET /session", "200 OK", r#"{"state":"logged_out"}"#.into()),
            (
                "POST /session/restore",
                "503 Service Unavailable",
                String::new(),
            ),
        ])
        .await;
        assert!(
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn an_older_wrapper_is_named_as_older_without_the_token() {
        // No /info route -> 404, like a 0.0.x wrapper.
        let port = a_routed_server(vec![]).await;
        let warning =
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .expect("a wrapper with no /info must warn");
        assert!(warning.message.contains("older"), "{}", warning.message);
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn a_wrong_version_wrapper_is_named_without_the_token() {
        let mut info = good_info();
        info["version"] = "0.0.2".into();
        let port = a_routed_server(vec![("GET /info", "200 OK", info.to_string())]).await;
        let warning =
            check_wrapper_session_requiring(&address_with_userinfo(port), &exactly_1_0_0())
                .await
                .expect("a wrong-version wrapper must warn");
        assert!(warning.message.contains("0.0.2"), "{}", warning.message);
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn a_wrapper_that_is_not_running_is_reported_without_the_token() {
        let url = address_with_userinfo(a_closed_port().await);
        let warning = check_wrapper_session_requiring(&url, &exactly_1_0_0())
            .await
            .expect("nothing is listening, so the check must warn");
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn the_older_sign_in_check_notices_a_newer_wrapper() {
        // /me is missing (404) but /info says 1.0.0.
        let port = a_routed_server(vec![("GET /info", "200 OK", good_info().to_string())]).await;
        let warning = check_wrapper_v2_auth(&address_with_userinfo(port))
            .await
            .expect("a missing /me must warn");
        assert!(warning.message.contains("1.0.0"), "{}", warning.message);
        assert!(
            warning.message.contains("Go back to"),
            "{}",
            warning.message
        );
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn the_session_check_follows_the_requirement_it_is_given() {
        let mut info = good_info();
        info["version"] = "1.0.1".into();
        let port = a_routed_server(vec![
            ("GET /info", "200 OK", info.to_string()),
            (
                "GET /session",
                "200 OK",
                r#"{"state":"authenticated"}"#.into(),
            ),
        ])
        .await;
        let url = address_with_userinfo(port);
        assert!(
            check_wrapper_session_requiring(&url, &WrapperRequirement::StableOneX)
                .await
                .is_none()
        );
        let warning = check_wrapper_session_requiring(&url, &exactly_1_0_0())
            .await
            .expect("4.1.1 must refuse 1.0.1");
        assert!(warning.message.contains("4.1.2"), "{}", warning.message);
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn the_older_sign_in_check_names_any_newer_1x_wrapper() {
        for (version, noticed) in [("1.0.1", true), ("1.7.0", true), ("2.0.0", false)] {
            let mut info = good_info();
            info["version"] = version.into();
            let port = a_routed_server(vec![("GET /info", "200 OK", info.to_string())]).await;
            let warning = check_wrapper_v2_auth(&address_with_userinfo(port))
                .await
                .expect("a missing /me must warn");
            assert_eq!(
                warning.message.contains("is the newer Wrapper v2"),
                noticed,
                "{version}: {}",
                warning.message
            );
            assert_no_userinfo(&warning.message);
        }
    }

    #[test]
    fn newer_wrapper_advice_leads_with_going_back_and_offers_a_trial_where_possible() {
        let needed = WrapperRequirement::Exact("0.0.2".to_string());
        for platform in ["macos", "windows-x86_64", "linux-x86_64", "linux-aarch64"] {
            let text = newer_wrapper_sentence("http://w", "1.0.1", Some(&needed), platform);
            let back = text.find("Go back to Wrapper v2 0.0.2.").expect(&text);
            let trial = text.find("GAMDL 4.1.2 or newer").expect(&text);
            assert!(back < trial, "{text}");
            assert!(text.contains("untested trial"), "{text}");
        }
        let older = WrapperRequirement::Exact("0.0.1".to_string());
        let text = newer_wrapper_sentence("http://w", "1.0.1", Some(&older), "macos");
        assert!(text.contains("Go back to Wrapper v2 0.0.1."), "{text}");
        let text = newer_wrapper_sentence("http://w", "1.0.1", None, "macos");
        assert!(text.contains("Go back to the older wrapper"), "{text}");
    }

    #[test]
    fn newer_wrapper_advice_never_names_gamdl_4_where_it_cannot_be_installed() {
        let needed = WrapperRequirement::Exact("0.0.2".to_string());
        for platform in ["windows-aarch64", "linux-armv7"] {
            let text = newer_wrapper_sentence("http://w", "1.0.1", Some(&needed), platform);
            assert!(text.ends_with("Go back to Wrapper v2 0.0.2."), "{text}");
            assert!(!text.contains("4.1.2"), "{text}");
            assert!(!text.contains("GAMDL Version Management"), "{text}");
        }
    }

    /// A server that notes each request line and answers by it. A request
    /// line listed in `silent` is never answered.
    async fn a_recording_server(
        routes: Vec<(&'static str, &'static str, String)>,
        silent: Vec<&'static str>,
    ) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        a_stalling_server(routes, silent, vec![]).await
    }

    /// [`a_recording_server`], plus request lines listed in `stalled`: these
    /// get a success status and a `Content-Length`, then no reply body.
    async fn a_stalling_server(
        routes: Vec<(&'static str, &'static str, String)>,
        silent: Vec<&'static str>,
        stalled: Vec<&'static str>,
    ) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        let routes = std::sync::Arc::new(routes);
        let silent = std::sync::Arc::new(silent);
        let stalled = std::sync::Arc::new(stalled);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (routes, silent, stalled, log) =
                    (routes.clone(), silent.clone(), stalled.clone(), log.clone());
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    let mut parts = text.split_whitespace();
                    let key = format!(
                        "{} {}",
                        parts.next().unwrap_or(""),
                        parts.next().unwrap_or("")
                    );
                    log.lock().unwrap().push(key.clone());
                    if silent.contains(&key.as_str()) {
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                        return;
                    }
                    if stalled.contains(&key.as_str()) {
                        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = socket.flush().await;
                        // Keep the connection open so the body never ends.
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                        return;
                    }
                    let (status, body) = routes
                        .iter()
                        .find(|(k, _, _)| *k == key)
                        .map(|(_, s, b)| (*s, b.clone()))
                        .unwrap_or(("404 Not Found", String::new()));
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (port, seen)
    }

    #[tokio::test]
    async fn a_me_check_that_timed_out_asks_nothing_more() {
        // /info would answer at once, so only the timeout rule keeps it unasked.
        let (port, seen) = a_recording_server(
            vec![("GET /info", "200 OK", good_info().to_string())],
            vec!["GET /me"],
        )
        .await;
        let warning = check_wrapper_v2_auth(&address_with_userinfo(port))
            .await
            .expect("a silent wrapper must warn");
        assert!(
            warning.message.contains("Could not query"),
            "{}",
            warning.message
        );
        assert_eq!(*seen.lock().unwrap(), vec!["GET /me".to_string()]);
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn a_me_reply_that_stalls_part_way_asks_nothing_more() {
        // The headers arrive, the body never does. /info would answer at once.
        let (port, seen) = a_stalling_server(
            vec![("GET /info", "200 OK", good_info().to_string())],
            vec![],
            vec!["GET /me"],
        )
        .await;
        let warning = check_wrapper_v2_auth(&address_with_userinfo(port))
            .await
            .expect("a stalled reply must warn");
        assert!(
            warning.message.contains("Could not query"),
            "{}",
            warning.message
        );
        assert!(
            warning
                .message
                .contains("timed out before the whole reply arrived"),
            "{}",
            warning.message
        );
        assert_eq!(*seen.lock().unwrap(), vec!["GET /me".to_string()]);
        assert_no_userinfo(&warning.message);
    }

    #[tokio::test]
    async fn the_newer_wrapper_question_gives_up_quickly() {
        let (port, seen) = a_recording_server(vec![], vec!["GET /info"]).await;
        let started = std::time::Instant::now();
        let warning = check_wrapper_v2_auth(&address_with_userinfo(port))
            .await
            .expect("a missing /me must warn");
        assert!(
            // Above the 3 s the extra question may take, with room for a
            // busy machine, and below a 7 s limit.
            started.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
        assert!(
            warning.message.contains("Could not query"),
            "{}",
            warning.message
        );
        assert!(seen.lock().unwrap().contains(&"GET /info".to_string()));
    }

    #[test]
    fn each_gamdl_release_gets_its_own_sign_in_check() {
        use crate::services::gamdl_capabilities::wrapper_era_of;
        let check =
            |v: &str| sign_in_check_for(checks_for_era(true, wrapper_era_of(v), true, true));
        for version in ["4.1.0", "4.1.1", "4.1.2", "4.2.0"] {
            assert_eq!(check(version), Some(SignInCheck::Session), "{version}");
        }
        for version in ["3.6", "3.8.1", "3.9.1", "4.0.2"] {
            assert_eq!(check(version), Some(SignInCheck::Me), "{version}");
        }
        assert_eq!(check("3.5.2"), None);
        assert_eq!(
            sign_in_check_for(checks_for_era(false, wrapper_era_of("4.1.2"), true, true)),
            None
        );
    }

    #[tokio::test]
    async fn the_chosen_sign_in_check_is_the_one_that_runs() {
        let signed_in = r#"{"state":"authenticated"}"#.to_string();
        let (port, seen) = a_recording_server(
            vec![
                ("GET /info", "200 OK", good_info().to_string()),
                ("GET /session", "200 OK", signed_in),
            ],
            vec![],
        )
        .await;
        let url = address_with_userinfo(port);
        assert!(run_sign_in_check(SignInCheck::Session, &url)
            .await
            .is_none());
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["GET /info".to_string(), "GET /session".to_string()]
        );

        let me = r#"{"auth":{"state":"authenticated"},"runtime":{"playback_ready":true}}"#;
        let (port, seen) =
            a_recording_server(vec![("GET /me", "200 OK", me.to_string())], vec![]).await;
        let url = address_with_userinfo(port);
        assert!(run_sign_in_check(SignInCheck::Me, &url).await.is_none());
        assert_eq!(*seen.lock().unwrap(), vec!["GET /me".to_string()]);
    }

    #[test]
    fn nothing_in_the_app_ever_asks_the_wrapper_for_its_credentials() {
        // `/session/credentials` hands out account tokens to anyone who
        // can reach the wrapper; MeedyaDL must never call it. The route
        // name is built in two pieces here so this test does not match
        // itself; comment lines are ignored.
        fn walk(dir: &std::path::Path, needle: &str, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, needle, hits);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    for (n, line) in text.lines().enumerate() {
                        if !line.trim_start().starts_with("//") && line.contains(needle) {
                            hits.push(format!("{}:{}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        let needle = ["/session", "/credentials"].concat();
        let mut hits = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &needle,
            &mut hits,
        );
        assert!(hits.is_empty(), "the credentials route is used: {hits:?}");
    }

    // ----------------------------------------------------------
    // Wrapper v2 1.0.0 sign-in
    // ----------------------------------------------------------

    fn err_body(code: &str) -> serde_json::Value {
        serde_json::json!({"error":{"code":code,"retryable":false,"restart_required":false}})
    }

    #[test]
    fn session_replies_map_to_plain_results() {
        use SessionStep::{Code, Login};
        let ok = map_session_reply(200, &serde_json::json!({"state":"authenticated"}), Login);
        assert_eq!(ok.status, "authenticated");

        let challenge =
            serde_json::json!({"status":"challenge","kind":"two_factor","challenge_id":"abc"});
        let wait = map_session_reply(202, &challenge, Login);
        assert_eq!(wait.status, "awaiting_2fa");
        assert!(!wait.message.unwrap().contains("abc"));

        let again = map_session_reply(202, &challenge, Code);
        assert_eq!(again.status, "awaiting_2fa");
        assert!(again.message.unwrap().contains("not accepted"));

        let other_kind = serde_json::json!({"kind":"something_else","challenge_id":"abc"});
        assert_eq!(map_session_reply(202, &other_kind, Login).status, "error");

        let bad_password = map_session_reply(502, &err_body("authentication_failed"), Login);
        assert_eq!(bad_password.status, "failed");
        assert!(bad_password
            .message
            .unwrap()
            .contains("Apple ID or password"));
        let bad_code = map_session_reply(502, &err_body("authentication_failed"), Code);
        assert_eq!(bad_code.status, "failed");
        let bad_code_text = bad_code.message.unwrap();
        assert!(bad_code_text.contains("sign in again"), "{bad_code_text}");
        assert!(!bad_code_text.contains("try again"), "{bad_code_text}");

        assert_eq!(
            map_session_reply(400, &err_body("invalid_auth_code"), Code).status,
            "failed"
        );
        for code in [
            "challenge_expired",
            "no_pending_challenge",
            "invalid_challenge",
        ] {
            let r = map_session_reply(503, &err_body(code), Code);
            assert_eq!(r.status, "error");
            assert!(r.message.unwrap().contains("Start the sign-in again"));
        }
        assert!(
            map_session_reply(409, &err_body("already_authenticated"), Login)
                .message
                .unwrap()
                .contains("already signed in")
        );
        let busy = map_session_reply(503, &err_body("worker_busy"), Login);
        assert!(busy.message.unwrap().contains("busy"));
        let starting = map_session_reply(503, &err_body("worker_unavailable"), Login);
        assert!(starting.message.unwrap().contains("not ready"));
        // Unknown code, and a body that is not JSON at all.
        assert_eq!(
            map_session_reply(502, &err_body("odd_thing"), Login).status,
            "error"
        );
        assert_eq!(
            map_session_reply(500, &serde_json::Value::Null, Login).status,
            "error"
        );
    }

    #[tokio::test]
    async fn session_login_needing_a_code_then_the_code_signs_in() {
        let port = a_routed_server(vec![
            (
                "POST /session/login",
                "202 Accepted",
                r#"{"status":"challenge","kind":"two_factor","challenge_id":"cid-1"}"#.into(),
            ),
            (
                "GET /session/challenge",
                "202 Accepted",
                r#"{"status":"challenge","kind":"two_factor","challenge_id":"cid-1"}"#.into(),
            ),
            (
                "POST /session/challenge",
                "200 OK",
                r#"{"state":"authenticated"}"#.into(),
            ),
        ])
        .await;
        let url = format!("http://127.0.0.1:{port}");
        let first = wrapper_session_login(&url, "me@example.com", &made_up_password()).await;
        assert_eq!(first.status, "awaiting_2fa");
        let second = wrapper_session_submit_code(&url, "123456").await;
        assert_eq!(second.status, "authenticated");
    }

    #[tokio::test]
    async fn the_code_is_sent_with_the_waiting_challenges_identifier() {
        let challenge =
            r#"{"status":"challenge","kind":"two_factor","challenge_id":"cid-7"}"#.to_string();
        let (port, seen) = a_scripted_server(move |key, _| match key {
            "GET /session/challenge" => ("202 Accepted".into(), vec![], challenge.clone()),
            "POST /session/challenge" => (
                "200 OK".into(),
                vec![],
                r#"{"state":"authenticated"}"#.into(),
            ),
            _ => ("404 Not Found".into(), vec![], String::new()),
        })
        .await;
        let url = format!("http://127.0.0.1:{port}");
        assert_eq!(
            wrapper_session_submit_code(&url, "123456").await.status,
            "authenticated"
        );
        let body = seen
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == "POST /session/challenge")
            .map(|(_, b)| serde_json::from_str::<serde_json::Value>(b).unwrap())
            .expect("the code was never posted");
        assert_eq!(body["challenge_id"], "cid-7");
        assert_eq!(body["code"], "123456");
    }

    #[tokio::test]
    async fn cancelling_posts_an_empty_code_for_the_waiting_challenge() {
        let challenge =
            r#"{"status":"challenge","kind":"two_factor","challenge_id":"cid-3"}"#.to_string();
        let (port, seen) = a_scripted_server(move |key, _| match key {
            "GET /session/challenge" => ("202 Accepted".into(), vec![], challenge.clone()),
            _ => (
                "502 Bad Gateway".into(),
                vec![],
                err_body("authentication_failed").to_string(),
            ),
        })
        .await;
        wrapper_session_cancel_code(&format!("http://127.0.0.1:{port}")).await;
        let body = seen
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == "POST /session/challenge")
            .map(|(_, b)| serde_json::from_str::<serde_json::Value>(b).unwrap())
            .expect("no cancel was posted");
        assert_eq!(body["challenge_id"], "cid-3");
        assert_eq!(body["code"], "");
    }

    #[tokio::test]
    async fn a_code_that_is_not_six_digits_never_reaches_the_wrapper() {
        let url = format!("http://127.0.0.1:{}", a_closed_port().await);
        for bad in ["", "12345", "1234567", "12345a", "١٢٣٤٥٦"] {
            let r = wrapper_session_submit_code(&url, bad).await;
            assert_eq!(r.status, "failed", "`{bad}`");
            assert!(r.message.unwrap().contains("6 digits"));
        }
    }

    #[tokio::test]
    async fn a_wrong_password_is_a_plain_failure_not_a_status_code() {
        let port = a_routed_server(vec![(
            "POST /session/login",
            "502 Bad Gateway",
            err_body("authentication_failed").to_string(),
        )])
        .await;
        let r = wrapper_session_login(
            &format!("http://127.0.0.1:{port}"),
            "me@example.com",
            &made_up_password(),
        )
        .await;
        assert_eq!(r.status, "failed");
    }

    #[tokio::test]
    async fn a_busy_wrapper_is_said_plainly_at_sign_in() {
        let port = a_routed_server(vec![(
            "POST /session/login",
            "503 Service Unavailable",
            err_body("worker_busy").to_string(),
        )])
        .await;
        let r = wrapper_session_login(
            &format!("http://127.0.0.1:{port}"),
            "a@b.c",
            &made_up_password(),
        )
        .await;
        assert_eq!(r.status, "error");
        assert!(r.message.unwrap().contains("busy"));
    }

    #[tokio::test]
    async fn cancel_with_nothing_waiting_is_quiet_and_sign_out_works() {
        let port = a_routed_server(vec![
            (
                "GET /session/challenge",
                "404 Not Found",
                err_body("no_pending_challenge").to_string(),
            ),
            (
                "POST /session/close",
                "200 OK",
                r#"{"state":"logged_out"}"#.into(),
            ),
        ])
        .await;
        let url = format!("http://127.0.0.1:{port}");
        wrapper_session_cancel_code(&url).await;
        assert!(wrapper_session_close(&url).await.is_ok());
    }

    #[tokio::test]
    async fn sign_out_busy_and_state_words() {
        let port = a_routed_server(vec![
            (
                "POST /session/close",
                "503 Service Unavailable",
                err_body("worker_busy").to_string(),
            ),
            (
                "GET /session",
                "200 OK",
                r#"{"state":"authenticated"}"#.into(),
            ),
        ])
        .await;
        let url = format!("http://127.0.0.1:{port}");
        assert!(wrapper_session_close(&url)
            .await
            .unwrap_err()
            .contains("busy"));
        assert_eq!(wrapper_session_state(&url).await.unwrap(), "authenticated");

        let busy = a_routed_server(vec![(
            "GET /session",
            "503 Service Unavailable",
            String::new(),
        )])
        .await;
        assert_eq!(
            wrapper_session_state(&format!("http://127.0.0.1:{busy}"))
                .await
                .unwrap(),
            "busy"
        );
    }

    #[tokio::test]
    async fn a_busy_wrapper_with_a_waiting_code_is_reported_as_awaiting_a_code() {
        let port = a_routed_server(vec![
            ("GET /session", "503 Service Unavailable", String::new()),
            (
                "GET /session/challenge",
                "202 Accepted",
                r#"{"status":"challenge","kind":"two_factor","challenge_id":"cid-9"}"#.into(),
            ),
        ])
        .await;
        assert_eq!(
            wrapper_session_state(&format!("http://127.0.0.1:{port}"))
                .await
                .unwrap(),
            "awaiting_code"
        );
    }

    #[tokio::test]
    async fn the_settings_status_never_asks_for_a_restore() {
        // Reading the status straight after a sign-out must not sign the
        // wrapper back in.
        let (port, seen) = a_scripted_server(|key, _| match key {
            "GET /session" => ("200 OK".into(), vec![], r#"{"state":"logged_out"}"#.into()),
            _ => (
                "200 OK".into(),
                vec![],
                r#"{"state":"authenticated"}"#.into(),
            ),
        })
        .await;
        assert_eq!(
            wrapper_session_state(&format!("http://127.0.0.1:{port}"))
                .await
                .unwrap(),
            "logged_out"
        );
        assert_eq!(count_seen(&seen, "POST /session/restore"), 0);
        assert_eq!(seen.lock().unwrap().len(), 1, "only one read is expected");
    }

    #[tokio::test]
    async fn a_password_or_code_never_appears_in_any_returned_text() {
        let password = made_up_password();
        const CODE: &str = "987654";
        let url_with_secrets = address_with_a_token(a_closed_port().await);
        let mut texts: Vec<String> = Vec::new();

        // Unreachable wrapper (the address itself carries secrets too).
        let r = wrapper_session_login(&url_with_secrets, "me@example.com", &password).await;
        texts.extend(r.message);
        let r = wrapper_session_submit_code(&url_with_secrets, CODE).await;
        texts.extend(r.message);
        texts.extend(wrapper_session_close(&url_with_secrets).await.err());
        texts.extend(wrapper_session_state(&url_with_secrets).await.err());

        // Wrappers that answer with every kind of error, some of which
        // (hostile or buggy) echo the password back in their own body.
        for (status, body) in [
            (
                "502 Bad Gateway",
                err_body("authentication_failed").to_string(),
            ),
            (
                "503 Service Unavailable",
                err_body("worker_busy").to_string(),
            ),
            (
                "500 Internal Server Error",
                format!("{{\"echo\":\"{password} {CODE}\"}}"),
            ),
            (
                "502 Bad Gateway",
                format!("{{\"error\":{{\"code\":\"{password}\"}}}}"),
            ),
        ] {
            let port = a_server_answering(status, &body).await;
            let url = format!("http://127.0.0.1:{port}");
            texts.extend(
                wrapper_session_login(&url, "me@example.com", &password)
                    .await
                    .message,
            );
            texts.extend(wrapper_session_submit_code(&url, CODE).await.message);
            texts.extend(wrapper_session_close(&url).await.err());
        }
        assert!(!texts.is_empty());
        for t in &texts {
            assert!(!t.contains(&password), "password leaked: {t}");
            assert!(!t.contains(CODE), "code leaked: {t}");
            for (position, hidden) in SECRETS.iter().enumerate() {
                assert!(!t.contains(hidden), "hidden value {position} leaked: {t}");
            }
        }
        // And the code that does not reach the log: the function bodies
        // contain no logging macro at all.
        let source = include_str!("health_check_service.rs");
        let start = source.find("pub async fn wrapper_session_login").unwrap();
        let end = source.find("// Output Path Writability Check").unwrap();
        let block = &source[start..end];
        assert!(!block.contains("log::") && !block.contains("emit_app_log"));
    }
}
