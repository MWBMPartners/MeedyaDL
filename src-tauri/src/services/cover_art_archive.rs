// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See the LICENSE file in the project
// root for full licence text.
//
//! Reads one release's front cover from the Cover Art Archive (#1621, D-144).
//!
//! The Cover Art Archive is run by the Internet Archive for MusicBrainz and
//! needs no key. Only the approved front picture of the exact release asked
//! for is ever used. There is deliberately NO fall-back to the picture of the
//! release's "group": the group holds every edition, and editions differ.
//! Not found, not approved, no front picture, a big or odd answer, or any
//! failure means "no cover", never an error shown to anyone.

/// The most bytes a cover download may be. A cover is a few megabytes at the
/// very most; anything bigger is refused rather than stored.
const MAX_COVER_BYTES: usize = 25 * 1024 * 1024;

const ARCHIVE_BASE: &str = "https://coverartarchive.org";

/// The address of a release's approved front picture, from the archive's
/// `release/<id>` answer. `None` when there is no image that is both marked
/// front and approved, or its address is not a web address.
pub(crate) fn front_image_url(json: &serde_json::Value) -> Option<String> {
    json.get("images")?
        .as_array()?
        .iter()
        .find(|img| {
            img.get("front").and_then(|v| v.as_bool()) == Some(true)
                && img.get("approved").and_then(|v| v.as_bool()) == Some(true)
        })
        .and_then(|img| img.get("image"))
        .and_then(|v| v.as_str())
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_string)
}

/// Downloads the approved front picture of one MusicBrainz release.
/// `Ok(None)` for every kind of "there is none" (including HTTP 404).
pub async fn fetch_front_cover(release_id: &str) -> Result<Option<Vec<u8>>, String> {
    // The id goes into an address, so only the exact id shape is allowed.
    if release_id.len() != 36
        || !release_id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return Ok(None);
    }
    let client = crate::utils::http_client::build_client(
        crate::utils::http_client::ClientConfig::with_timeout(30)
            .user_agent(crate::utils::http_client::APP_USER_AGENT),
    )?;
    let response = client
        .get(format!("{ARCHIVE_BASE}/release/{release_id}"))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Cover Art Archive request failed: {e}"))?;
    let status = response.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(format!("Cover Art Archive returned HTTP {status}"));
    }
    let json: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse Cover Art Archive answer: {e}"))?;
    let Some(url) = front_image_url(&json) else {
        return Ok(None);
    };
    let image = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Cover Art Archive picture request failed: {e}"))?;
    if image.status().as_u16() == 404 {
        return Ok(None);
    }
    if !image.status().is_success() {
        return Err(format!(
            "Cover Art Archive picture returned HTTP {}",
            image.status()
        ));
    }
    if image
        .content_length()
        .is_some_and(|n| n > MAX_COVER_BYTES as u64)
    {
        return Ok(None);
    }
    let bytes = image
        .bytes()
        .await
        .map_err(|e| format!("Cover Art Archive picture read failed: {e}"))?;
    if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
        return Ok(None);
    }
    Ok(Some(bytes.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The answers below follow the archive's documented shape; they are NOT
    // recorded answers.

    #[test]
    fn the_approved_front_image_is_chosen() {
        let json = serde_json::json!({"images":[
            {"front":false,"approved":true,"image":"https://x/back.jpg"},
            {"front":true,"approved":true,"image":"https://x/front.jpg"}]});
        assert_eq!(
            front_image_url(&json).as_deref(),
            Some("https://x/front.jpg")
        );
    }

    #[test]
    fn a_front_image_that_is_not_approved_is_not_used() {
        let json = serde_json::json!({"images":[
            {"front":true,"approved":false,"image":"https://x/front.jpg"}]});
        assert_eq!(front_image_url(&json), None);
    }

    #[test]
    fn no_front_image_or_no_images_gives_nothing() {
        assert_eq!(
            front_image_url(&serde_json::json!({"images":[
                {"front":false,"approved":true,"image":"https://x/b.jpg"}]})),
            None
        );
        assert_eq!(front_image_url(&serde_json::json!({"images":[]})), None);
        assert_eq!(front_image_url(&serde_json::json!({})), None);
    }

    #[test]
    fn an_image_address_that_is_not_a_web_address_is_refused() {
        let json = serde_json::json!({"images":[
            {"front":true,"approved":true,"image":"file:///etc/passwd"}]});
        assert_eq!(front_image_url(&json), None);
    }

    #[tokio::test]
    async fn an_odd_release_id_is_answered_without_any_request() {
        assert_eq!(fetch_front_cover("../x").await, Ok(None));
        assert_eq!(fetch_front_cover("").await, Ok(None));
    }
}
