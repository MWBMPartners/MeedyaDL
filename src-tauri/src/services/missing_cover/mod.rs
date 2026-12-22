// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See the LICENSE file in the project
// root for full licence text.
//
//! Filling in a cover that an album arrived without (#1621, D-129, D-144).
//!
//! Built so far (steps S1 to S4 of the plan): the settings, the public
//! catalogue calls in `apple_music_api.rs`, the matching rules in
//! [`match_rules`], and the MusicBrainz and Cover Art Archive reads. NOT
//! built yet: the part that ties them together and the hook that calls it
//! after a Spotify download (steps S5 and S6, which need the tags a real
//! Spotify download writes, recorded on a machine with Spotify developer
//! access). Nothing in the app calls this module yet.

pub mod match_rules;

#[cfg(test)]
mod tests {
    /// Hard rule (D-129, D-144): no Spotify embed-lookup or Spotify API
    /// request is ever made to get a cover. A Spotify link is only a lookup key at
    /// MusicBrainz. This reads every source file and fails if one names
    /// Spotify's embed-lookup service. The word is built from pieces so this file
    /// does not trip itself.
    #[test]
    fn no_source_file_asks_spotify_for_a_cover() {
        let needle = format!("{}{}", "oem", "bed");
        let mut stack = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut checked = 0;
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    assert!(
                        !text.to_lowercase().contains(&needle),
                        "{} mentions Spotify's cover lookup service",
                        path.display()
                    );
                    checked += 1;
                }
            }
        }
        assert!(
            checked > 50,
            "the source test found too few files ({checked})"
        );
    }
}
