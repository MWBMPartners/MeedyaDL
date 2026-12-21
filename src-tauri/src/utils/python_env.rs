// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The one way MeedyaDL starts a Python program (pip, venv, probes, GAMDL).
//!
//! The person's own environment variables can change what a Python program
//! does: load other code (`PYTHONPATH`), record the secret keys of the
//! network connection (`SSLKEYLOGFILE`), or send an install somewhere else
//! (`PIP_TARGET`). They are removed here, and settings needed on company
//! networks (proxies, certificates) are kept. A test checks that no other
//! file starts Python without going through this.

use std::ffi::OsStr;

use tokio::process::Command;

/// Removed from every Python program.
const REMOVED: &[&str] = &[
    "SSLKEYLOGFILE",
    "PYTHONPATH",
    "PYTHONHOME",
    "PYTHONSTARTUP",
    "PYTHONUSERBASE",
    "PYTHONINSPECT",
    "PYTHONBREAKPOINT",
];

/// The only `PIP_*` settings pip may inherit: where to fetch from and how to
/// connect. Everything else (target folder, constraints, ...) is removed.
const PIP_KEPT: &[&str] = &[
    "INDEX_URL",
    "EXTRA_INDEX_URL",
    "CERT",
    "CLIENT_CERT",
    "PROXY",
    "TRUSTED_HOST",
    "TIMEOUT",
    "DEFAULT_TIMEOUT",
    "RETRIES",
    "CACHE_DIR",
    "NO_CACHE_DIR",
];

fn is_removed(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    REMOVED.contains(&name.as_str()) || name.starts_with("APPLE_AUTH_")
}

fn is_removed_for_pip(name: &str) -> bool {
    name.to_ascii_uppercase()
        .strip_prefix("PIP_")
        .is_some_and(|rest| !PIP_KEPT.contains(&rest))
}

/// A command running the Python program `program`, with a cleaned
/// environment.
pub fn python_command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(is_removed) {
            cmd.env_remove(&name);
        }
    }
    // The named ones are removed even when not set now, so that a test can
    // see them and nothing set later slips through.
    for name in REMOVED {
        cmd.env_remove(name);
    }
    cmd.env("PYTHONNOUSERSITE", "1");
    cmd.env("PYTHONSAFEPATH", "1");
    cmd
}

/// A command running `python -m pip`, with pip's own settings cleaned too.
/// The caller adds what comes after `pip` (`install`, `download`, ...). The
/// process is ended if the command is dropped.
pub fn pip_command(python: impl AsRef<OsStr>) -> Command {
    let mut cmd = python_command(python);
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(is_removed_for_pip) {
            cmd.env_remove(&name);
        }
    }
    for name in [
        "PIP_TARGET",
        "PIP_PREFIX",
        "PIP_ROOT",
        "PIP_USER",
        "PIP_CONSTRAINT",
    ] {
        cmd.env_remove(name);
    }
    cmd.args(["-m", "pip"]);
    cmd.kill_on_drop(true);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the command says about `name`: `None` = inherited unchanged,
    /// `Some(None)` = removed.
    fn setting(cmd: &Command, name: &str) -> Option<Option<String>> {
        cmd.as_std()
            .get_envs()
            .find(|(k, _)| *k == OsStr::new(name))
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn python_is_started_without_the_dangerous_variables() {
        let cmd = python_command("python3");
        for name in ["SSLKEYLOGFILE", "PYTHONPATH", "PYTHONHOME", "PYTHONSTARTUP"] {
            assert_eq!(setting(&cmd, name), Some(None), "{name}");
        }
        assert_eq!(setting(&cmd, "PYTHONSAFEPATH"), Some(Some("1".into())));
        assert_eq!(setting(&cmd, "PYTHONNOUSERSITE"), Some(Some("1".into())));
        // Left alone: a company proxy or certificate keeps working.
        for name in ["HTTPS_PROXY", "SSL_CERT_FILE", "REQUESTS_CA_BUNDLE"] {
            assert_eq!(setting(&cmd, name), None, "{name}");
        }
    }

    #[test]
    fn only_connection_settings_reach_pip() {
        let cmd = pip_command("python3");
        for name in [
            "PIP_TARGET",
            "PIP_PREFIX",
            "PIP_ROOT",
            "PIP_USER",
            "PIP_CONSTRAINT",
        ] {
            assert_eq!(setting(&cmd, name), Some(None), "{name}");
        }
        assert_eq!(setting(&cmd, "PIP_INDEX_URL"), None);
        assert!(is_removed_for_pip("pip_target"));
        assert!(is_removed_for_pip("PIP_CONFIG_FILE"));
        assert!(!is_removed_for_pip("PIP_INDEX_URL"));
        assert!(!is_removed_for_pip("PIP_CERT"));
        assert!(is_removed("apple_auth_token"));
    }

    /// Nothing outside this module starts a Python program directly.
    #[test]
    fn every_python_program_is_started_here() {
        let sources = [
            (
                "gamdl_service.rs",
                include_str!("../services/gamdl_service.rs"),
            ),
            (
                "pip_engine_service.rs",
                include_str!("../services/pip_engine_service.rs"),
            ),
            (
                "spotify_service.rs",
                include_str!("../services/spotify_service.rs"),
            ),
            (
                "python_manager.rs",
                include_str!("../services/python_manager.rs"),
            ),
            (
                "engine_env/install.rs",
                include_str!("../services/engine_env/install.rs"),
            ),
            (
                "engine_env/migrate.rs",
                include_str!("../services/engine_env/migrate.rs"),
            ),
            (
                "engine_env/service.rs",
                include_str!("../services/engine_env/service.rs"),
            ),
            (
                "gamdl_install/run.rs",
                include_str!("../services/gamdl_install/run.rs"),
            ),
            (
                "gamdl_install/mod.rs",
                include_str!("../services/gamdl_install/mod.rs"),
            ),
            (
                "commands/dependencies.rs",
                include_str!("../commands/dependencies.rs"),
            ),
        ];
        for (name, source) in sources {
            // Test code may build commands of its own.
            let source = source.replace("\r\n", "\n");
            let code = source
                .split("#[cfg(test)]\nmod ")
                .next()
                .unwrap_or_default();
            for (at, _) in code.match_indices("Command::new(") {
                let rest = &code[at + "Command::new(".len()..];
                // Finding a program on PATH is not Python.
                assert!(
                    rest.starts_with("which_cmd)"),
                    "{name}: start Python with python_env::python_command, not Command::new({}",
                    &rest[..rest.len().min(40)]
                );
            }
        }
    }

    /// Only the one install module runs `pip install` (#1584): GAMDL and every
    /// other engine go through it, the others into their own environments.
    #[test]
    fn pip_install_happens_in_one_place_only() {
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("src").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).expect("source");
                    let text = text.replace("\r\n", "\n");
                    let code = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
                    let squeezed: String = code.split_whitespace().collect();
                    if squeezed.contains("pip_command(") && squeezed.contains("\"install\"") {
                        found.push(path.to_string_lossy().replace('\\', "/"));
                    }
                    assert!(
                        !squeezed.contains("\"pip\",\"install\""),
                        "{}: use python_env::pip_command",
                        path.display()
                    );
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&src, &mut found);
        found.sort();
        let names: Vec<_> = found
            .iter()
            .map(|p| p.rsplit_once("src/").map_or(p.as_str(), |(_, r)| r))
            .collect();
        assert_eq!(names, ["services/gamdl_install/run.rs"]);
    }
}
