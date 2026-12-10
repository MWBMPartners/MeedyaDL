// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See the LICENSE file in the project root.
//
//! Test-only helper: compare produced text with a checked-in "golden" file.
//!
//! Used by the tests that pin what MeedyaDL sends to, and reads from, GAMDL
//! 3.x and 4.x while support for a later GAMDL is prepared
//! (`docs/plans/2026-12-10-gamdl5-preparation-plan.md`, step 1.1). A change
//! to an expected file is a change of behaviour and must be meant. After
//! such a change, set `MEEDYADL_BLESS_GOLDEN=1`, run the tests, and read
//! the difference before committing it.

use std::path::Path;

/// Compares `actual` with `src/<relative>`. Windows line endings in a
/// checkout are ignored.
pub(crate) fn assert_golden(relative: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(relative);
    if std::env::var_os("MEEDYADL_BLESS_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().expect("golden file has a folder"))
            .expect("create golden folder");
        std::fs::write(&path, actual).expect("write golden file");
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
        .replace("\r\n", "\n");
    for (i, (want, got)) in expected.lines().zip(actual.lines()).enumerate() {
        assert_eq!(want, got, "{relative} differs at line {}", i + 1);
    }
    assert_eq!(expected, actual, "{relative} differs in length");
}

/// An argument list as lines: a flag and its values share a line, every
/// item quoted so that boundaries are exact.
pub(crate) fn args_block(args: &[String]) -> String {
    let mut out = String::new();
    for arg in args {
        if arg.starts_with('-') || out.is_empty() {
            out.push_str("\n ");
        }
        out.push(' ');
        out.push_str(&format!("{arg:?}"));
    }
    out.push('\n');
    out.trim_start_matches('\n').to_string()
}
