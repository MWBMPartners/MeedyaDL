// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
// Tauri build script. This is executed by Cargo before compiling the main
// application. It runs Tauri's code generation to produce the necessary
// bindings between the Rust backend and the web frontend.

fn main() {
    embed_gamdl_locks();
    embed_engine_locks();

    // On Windows (MSVC), put the application manifest into every program
    // this package links -- the app AND the `cargo test` programs -- instead
    // of letting Tauri put it into the app only.
    //
    // Why: the manifest asks Windows for Common Controls version 6. Tauri's
    // menu and dialog code calls functions that only exist in version 6.
    // tauri-build embeds its manifest through a resource that is linked into
    // binaries only (`cargo:rustc-link-arg-bins`), so the library's unit-test
    // program had no manifest. As soon as a test reached code that keeps a
    // copy of the app handle (and so, through it, Tauri's menu code), Windows
    // refused to start the whole test program with STATUS_ENTRYPOINT_NOT_FOUND
    // (0xc0000139) before a single test ran. Giving every program the same
    // manifest means no future test can trip this again. This is the approach
    // Tauri's own documentation and examples use.
    //
    // Other platforms and Windows GNU builds are unchanged.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "windows" && target_env == "msvc" {
        embed_windows_manifest_everywhere();
        let attributes = tauri_build::Attributes::new().windows_attributes(
            // Tauri must not add its own copy as well: two manifests in one
            // program is an error.
            tauri_build::WindowsAttributes::new_without_app_manifest(),
        );
        tauri_build::try_build(attributes).expect("failed to run tauri-build");
    } else {
        // Run Tauri's build-time code generation
        // This generates the context used by tauri::generate_context!() in main.rs
        tauri_build::build();
    }
}

/// Tells the MSVC linker to embed `windows-app-manifest.xml` into every
/// program this package links (app, tests, examples, benches).
/// `cargo:rustc-link-arg` (no `-bins` suffix) is what makes it reach the
/// test programs.
fn embed_windows_manifest_everywhere() {
    let manifest = std::path::Path::new(
        &std::env::var("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("windows-app-manifest.xml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
}

/// Writes `$OUT_DIR/gamdl_locks.rs`, which compiles every GAMDL file list in
/// `gamdl-locks/` (and the wheel MeedyaDL ships) into the app, so that the
/// signed binary is the only source of the fingerprints.
fn embed_gamdl_locks() {
    use std::fmt::Write as _;

    let folder = std::path::Path::new(
        &std::env::var("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("gamdl-locks");
    println!("cargo:rerun-if-changed={}", folder.display());
    println!("cargo:rerun-if-changed={}", folder.join("wheels").display());

    let files = |folder: &std::path::Path, ending: &str| {
        let mut found: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(folder)
            .expect("gamdl-locks folder")
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                name.ends_with(ending).then(|| (name, e.path()))
            })
            .collect();
        found.sort();
        found
    };

    let mut code = format!(
        "pub static INDEX: &str = include_str!({:?});\n\
         pub static LOCK_TEXTS: &[(&str, &str)] = &[\n",
        folder.join("index.toml")
    );
    for (name, path) in files(&folder, ".txt") {
        let version = name.trim_start_matches("gamdl-").trim_end_matches(".txt");
        println!("cargo:rerun-if-changed={}", path.display());
        let _ = writeln!(code, "    ({version:?}, include_str!({path:?})),");
    }
    code.push_str("];\npub static VENDORED_WHEELS: &[(&str, &[u8])] = &[\n");
    for (name, path) in files(&folder.join("wheels"), ".whl") {
        println!("cargo:rerun-if-changed={}", path.display());
        let _ = writeln!(code, "    ({name:?}, include_bytes!({path:?})),");
    }
    code.push_str("];\n");
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("Cargo sets OUT_DIR"))
        .join("gamdl_locks.rs");
    std::fs::write(out, code).expect("write gamdl_locks.rs");
}

/// Writes `$OUT_DIR/engine_locks.rs`, which compiles the checked file lists of
/// the other Python engines (`engine-locks/<engine>/`, #1584) into the app,
/// the same way [`embed_gamdl_locks`] does for GAMDL. A folder with an index
/// and no list files is fine: it means no list has been made yet.
fn embed_engine_locks() {
    use std::fmt::Write as _;

    let root = std::path::Path::new(
        &std::env::var("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("engine-locks");
    println!("cargo:rerun-if-changed={}", root.display());

    let mut engines: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect();
    engines.sort();

    let mut code = String::from(
        "pub type EngineEntry = (&'static str, &'static str, &'static [(&'static str, &'static str)]);\n\
         pub static ENGINES: &[EngineEntry] = &[\n",
    );
    for (engine, folder) in engines {
        println!("cargo:rerun-if-changed={}", folder.display());
        let index = folder.join("index.toml");
        if !index.is_file() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", index.display());
        let prefix = format!("{engine}-");
        let mut texts: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(&folder)
            .expect("engine-locks folder")
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let version = name
                    .strip_prefix(&prefix)?
                    .strip_suffix(".txt")?
                    .to_string();
                Some((version, e.path()))
            })
            .collect();
        texts.sort();
        let _ = writeln!(code, "    ({engine:?}, include_str!({index:?}), &[");
        for (version, path) in texts {
            println!("cargo:rerun-if-changed={}", path.display());
            let _ = writeln!(code, "        ({version:?}, include_str!({path:?})),");
        }
        code.push_str("    ]),\n");
    }
    code.push_str("];\n");
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("Cargo sets OUT_DIR"))
        .join("engine_locks.rs");
    std::fs::write(out, code).expect("write engine_locks.rs");
}
