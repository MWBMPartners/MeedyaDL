// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Recognising folders a sync service watches (#1448, step S4a).
// =============================================================
//
// MeedyaDL's hidden working folders must not be uploaded by a sync service
// while a download is being put together (D-082). This file only looks at the
// SHAPE of a path (its folder names); it never touches the disk. A service it
// does not know falls back to the safe route: the working folders stay inside
// the library with `.nosync`, and one warning says so.

use std::path::{Component, Path};

/// A folder-sync service (or the Music app's drop-in folder) a path is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncService {
    ICloud,
    Dropbox,
    OneDrive,
    GoogleDrive,
    /// A macOS "File Provider" folder under `Library/CloudStorage`, whose
    /// service is not one of the named ones.
    OtherCloudStorage,
    /// The Music app's "Automatically Add" folder: anything put there is
    /// imported and removed at once.
    MusicAutoAdd,
}

impl SyncService {
    /// Plain-English name for the activity log.
    pub fn label(self) -> &'static str {
        match self {
            Self::ICloud => "iCloud Drive",
            Self::Dropbox => "Dropbox",
            Self::OneDrive => "OneDrive",
            Self::GoogleDrive => "Google Drive",
            Self::OtherCloudStorage => "a cloud-storage folder",
            Self::MusicAutoAdd => "the Music app's automatic-add folder",
        }
    }

    /// Whether the service is known to honour a `.nosync` folder name. Only
    /// iCloud does (D-082).
    pub fn honours_nosync(self) -> bool {
        matches!(self, Self::ICloud)
    }
}

/// The sync service `path` is inside, judged from its folder names alone.
pub fn sync_service_of(path: &Path) -> Option<SyncService> {
    let names: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect();
    for (i, name) in names.iter().enumerate() {
        // macOS shows the folder under a plain name but stores it with
        // `.localized` ("Automatically Add to Music.localized"); older
        // iTunes versions called it "Automatically Add to iTunes".
        let name = name.as_str().trim_end_matches(".localized");
        if name == "automatically add to music" || name == "automatically add to itunes" {
            return Some(SyncService::MusicAutoAdd);
        }
        if name == "icloud drive" || name == "com~apple~clouddocs" {
            return Some(SyncService::ICloud);
        }
        if name == "dropbox" || name.starts_with("dropbox (") {
            return Some(SyncService::Dropbox);
        }
        if name == "onedrive" || name.starts_with("onedrive -") || name.starts_with("onedrive-") {
            return Some(SyncService::OneDrive);
        }
        if name == "google drive" || name.starts_with("googledrive-") {
            return Some(SyncService::GoogleDrive);
        }
        if name == "cloudstorage" && i > 0 && names[i - 1] == "library" {
            // The next folder names the service, e.g. `Dropbox` or
            // `OneDrive-Personal` or `GoogleDrive-name@example.com`.
            return Some(match names.get(i + 1).map(String::as_str) {
                Some(n) if n.starts_with("dropbox") => SyncService::Dropbox,
                Some(n) if n.starts_with("onedrive") => SyncService::OneDrive,
                Some(n) if n.starts_with("googledrive") => SyncService::GoogleDrive,
                Some(n) if n.starts_with("icloud") => SyncService::ICloud,
                _ => SyncService::OtherCloudStorage,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svc(p: &str) -> Option<SyncService> {
        sync_service_of(Path::new(p))
    }

    #[test]
    fn each_known_service_is_recognised() {
        assert_eq!(
            svc("/Users/a/Library/Mobile Documents/com~apple~CloudDocs/Music"),
            Some(SyncService::ICloud)
        );
        assert_eq!(
            svc("/Users/a/iCloud Drive/Music"),
            Some(SyncService::ICloud)
        );
        assert_eq!(svc("/Users/a/Dropbox/Music"), Some(SyncService::Dropbox));
        assert_eq!(
            svc("/Users/a/Dropbox (Personal)/Music"),
            Some(SyncService::Dropbox)
        );
        assert_eq!(svc("/Users/a/OneDrive/Music"), Some(SyncService::OneDrive));
        assert_eq!(
            svc("/Users/a/OneDrive - Contoso/Music"),
            Some(SyncService::OneDrive)
        );
        assert_eq!(
            svc("/Users/a/Google Drive/My Drive/Music"),
            Some(SyncService::GoogleDrive)
        );
        assert_eq!(
            svc("/Users/a/Music/Music/Media.localized/Automatically Add to Music.localized"),
            Some(SyncService::MusicAutoAdd)
        );
        assert_eq!(
            svc("/Users/a/Music/iTunes/iTunes Media/Automatically Add to iTunes/x"),
            Some(SyncService::MusicAutoAdd)
        );
        assert_eq!(
            svc("/Users/a/Music/Media/Automatically Add to Music/x"),
            Some(SyncService::MusicAutoAdd)
        );
    }

    #[test]
    fn file_provider_folders_name_their_service_or_stay_generic() {
        assert_eq!(
            svc("/Users/a/Library/CloudStorage/Dropbox/Music"),
            Some(SyncService::Dropbox)
        );
        assert_eq!(
            svc("/Users/a/Library/CloudStorage/OneDrive-Personal/Music"),
            Some(SyncService::OneDrive)
        );
        assert_eq!(
            svc("/Users/a/Library/CloudStorage/GoogleDrive-me@x.com/My Drive"),
            Some(SyncService::GoogleDrive)
        );
        assert_eq!(
            svc("/Users/a/Library/CloudStorage/Box-Box/Music"),
            Some(SyncService::OtherCloudStorage)
        );
        // `CloudStorage` not under `Library` is just a name.
        assert_eq!(svc("/Users/a/CloudStorage/Box/Music"), None);
    }

    #[test]
    fn ordinary_folders_are_not_synced() {
        assert_eq!(svc("/Users/a/Music"), None);
        assert_eq!(svc("/Volumes/Portable/Music"), None);
        assert_eq!(svc("/home/a/dropbox_backup_notes/Music"), None);
    }

    #[test]
    fn only_icloud_honours_nosync() {
        assert!(SyncService::ICloud.honours_nosync());
        assert!(!SyncService::Dropbox.honours_nosync());
        assert!(!SyncService::MusicAutoAdd.honours_nosync());
    }
}
