// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Metadata tag registry — the shared MeedyaSuite-core list
// ========================================================
//
// The tag list, the names and the rules for reading values out of a service's
// answer all live in the shared `meedya-metadata` crate
// (`meedya_core::metadata`), so MeedyaDL, MeedyaConverter and MeedyaManager
// write the same names. This module only re-exports them under the names the
// rest of this app already uses.
//
// Entries marked `auto_write = false` in the shared list are written by the
// app itself (for example the date the service last updated an album, #1444,
// and Apple Music's own numbers, #1447), so that they go only into files the
// current download wrote.
//
// @see meedya_core::metadata::registry — the shared list
// @see services/metadata_tag_service.rs — writes the tags

/// The names the app writes itself, under the names this app has used so far.
pub use meedya_core::metadata::names::{
    ALBUM_LAST_MODIFIED as ITUNES_LAST_MODIFIED_TAG,
    APPLE_MUSIC_ALBUM_ID as APPLE_MUSIC_ALBUM_ID_TAG,
    APPLE_MUSIC_FORMER_ALBUM_IDS as APPLE_MUSIC_FORMER_ALBUM_IDS_TAG,
    APPLE_MUSIC_FORMER_SONG_IDS as APPLE_MUSIC_FORMER_SONG_IDS_TAG,
    APPLE_MUSIC_SONG_ID as APPLE_MUSIC_SONG_ID_TAG, LAST_MODIFIED as SOURCE_LAST_MODIFIED_TAG,
};
pub use meedya_core::metadata::names::{ITUNES_NAMESPACE, MEEDYA_NAMESPACE};
pub use meedya_core::metadata::registry::{
    all_known_paths, extract_json_value, value_to_string, TagRegistry, TagScope, TagValueType,
    TAG_REGISTRY,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared entry for the date a service last updated an album must be
    /// one the app writes itself (#1444): the automatic pass would stamp it on
    /// every file in the folder whose album matches, older ones included.
    #[test]
    fn the_last_updated_date_is_written_by_the_app_from_the_right_field() {
        let entry = TAG_REGISTRY
            .album_tags
            .iter()
            .find(|d| d.id == "last_modified_date")
            .expect("the shared list has last_modified_date");
        assert!(!entry.auto_write);
        assert_eq!(entry.json_path, "attributes.lastModifiedDate");
    }
}
