// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// How this copy of MeedyaDL was installed, as far as updating is concerned
// (#1504, D-138).
// =====================================================================
//
// The update add-on knows how to install a .deb, an .rpm, an AppImage and the
// Windows and macOS packages. It does NOT know about the Arch Linux package:
// left alone it would treat such a copy as an AppImage and try to put one over
// `/usr/bin/meedyadl`, which can never be right. So a copy installed from the
// Arch package is recognised here, asks the update list for exactly the Arch
// entry, and is installed by MeedyaDL itself with the system's own package
// tool, after the add-on has downloaded and signature-checked the file.
//
// Every other kind of install keeps exactly the path it has today: for them
// `updater_key` answers `None`, which means "let the add-on choose".
//
// Everything in this file that makes a decision is a pure function, so it is
// tested without an Arch machine.

use std::path::Path;

/// The one entry of the update list that belongs to the Arch package.
///
/// Kept in step with the row in `scripts/release/updater-manifest.sh`, which is
/// the only place the release workflow learns it from.
pub const PACMAN_UPDATER_KEY: &str = "linux-x86_64-pacman";

/// Where the system's package tool lives. Checked with `is_trusted_binary`
/// before it is run.
pub const PACMAN_PATH: &str = "/usr/bin/pacman";

/// How this copy got onto the computer, reduced to what updating cares about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// Installed from the Arch Linux package.
    Pacman,
    /// Anything else: the add-on's own handling applies, unchanged.
    Other,
}

impl InstallKind {
    /// The kind of install this running program is. The build marks each
    /// bundle type into the program, so this needs no guessing.
    pub fn current() -> Self {
        Self::from_bundle_type(tauri::utils::platform::bundle_type())
    }

    /// Pure half of [`InstallKind::current`], for tests.
    pub fn from_bundle_type(bundle: Option<tauri::utils::config::BundleType>) -> Self {
        match bundle {
            Some(tauri::utils::config::BundleType::Pacman) => Self::Pacman,
            _ => Self::Other,
        }
    }
}

/// The update-list entry this copy must ask for, or `None` to let the add-on
/// choose as it always has.
///
/// Only an Arch package on 64-bit Intel/AMD Linux gets an answer: that is the
/// only Arch package built.
pub fn updater_key(os: &str, arch: &str, kind: InstallKind) -> Option<String> {
    if kind == InstallKind::Pacman && os == "linux" && arch == "x86_64" {
        Some(PACMAN_UPDATER_KEY.to_string())
    } else {
        None
    }
}

/// The arguments handed to the package tool (after the elevation helper and
/// the tool's own path): install this one file, without asking questions.
/// A list of arguments, never a shell line.
pub fn pacman_install_args(package: &Path) -> Vec<String> {
    vec![
        "-U".to_string(),
        "--noconfirm".to_string(),
        package.to_string_lossy().into_owned(),
    ]
}

/// True when the bytes begin with the zstd file marker (28 B5 2F FD). A cheap
/// sanity check before the file is handed to the package tool; the real
/// protection is the signature check done during the download.
pub fn looks_like_zstd(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
}

/// The file name the downloaded package is kept under. The version comes from
/// the update list, so anything outside letters, digits, dot, dash and
/// underscore is turned into an underscore before it becomes part of a name.
pub fn package_file_name(version: &str) -> String {
    let safe: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("MeedyaDL_{safe}_x86_64.pkg.tar.zst")
}

/// The words shown when the update was downloaded but could not be installed
/// (no password prompt available, the prompt was refused, or the package tool
/// was busy). The file is kept so the command below works.
pub fn manual_install_message(package: &Path) -> String {
    format!(
        "MeedyaDL downloaded the update but could not install it. \
         To finish, run: sudo pacman -U {}",
        package.display()
    )
}

/// The words shown on the Updates page for a copy installed from the Arch
/// package when the newest release has no package yet.
pub const NO_PACKAGE_REASON: &str = "This copy was installed from the Arch Linux package, \
     which is published with test (alpha) builds only for now.";

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::utils::config::BundleType;

    #[test]
    fn only_the_pacman_bundle_is_pacman() {
        for b in [
            BundleType::Deb,
            BundleType::Rpm,
            BundleType::AppImage,
            BundleType::Msi,
            BundleType::Nsis,
            BundleType::App,
            BundleType::Dmg,
        ] {
            assert_eq!(InstallKind::from_bundle_type(Some(b)), InstallKind::Other);
        }
        assert_eq!(InstallKind::from_bundle_type(None), InstallKind::Other);
        assert_eq!(
            InstallKind::from_bundle_type(Some(BundleType::Pacman)),
            InstallKind::Pacman
        );
    }

    #[test]
    fn updater_key_is_only_for_pacman_on_linux_x86_64() {
        for kind in [InstallKind::Pacman, InstallKind::Other] {
            for os in ["linux", "darwin", "windows", "unknown"] {
                for arch in ["x86_64", "aarch64", "armv7", "unknown"] {
                    let want = (kind == InstallKind::Pacman && os == "linux" && arch == "x86_64")
                        .then(|| "linux-x86_64-pacman".to_string());
                    assert_eq!(updater_key(os, arch, kind), want, "{kind:?} {os} {arch}");
                }
            }
        }
    }

    #[test]
    fn install_arguments_are_exactly_these() {
        let args = pacman_install_args(Path::new("/home/a b/cache/x.pkg.tar.zst"));
        assert_eq!(args, ["-U", "--noconfirm", "/home/a b/cache/x.pkg.tar.zst"]);
    }

    #[test]
    fn zstd_marker_check() {
        assert!(looks_like_zstd(&[0x28, 0xB5, 0x2F, 0xFD, 0x00]));
        assert!(!looks_like_zstd(&[0x28, 0xB5, 0x2F]));
        assert!(!looks_like_zstd(b"<html>not a package</html>"));
        assert!(!looks_like_zstd(&[]));
    }

    #[test]
    fn file_name_cannot_escape_its_folder() {
        assert_eq!(
            package_file_name("1.13.0-alpha.111"),
            "MeedyaDL_1.13.0-alpha.111_x86_64.pkg.tar.zst"
        );
        let n = package_file_name("../../etc/x y");
        assert!(!n.contains('/') && !n.contains(' '));
        assert!(n.starts_with("MeedyaDL_") && n.ends_with("_x86_64.pkg.tar.zst"));
    }

    #[test]
    fn manual_message_names_the_kept_file() {
        let m = manual_install_message(Path::new("/c/x.pkg.tar.zst"));
        assert!(m.contains("sudo pacman -U /c/x.pkg.tar.zst"));
        assert!(m.starts_with("MeedyaDL downloaded the update"));
    }
}
