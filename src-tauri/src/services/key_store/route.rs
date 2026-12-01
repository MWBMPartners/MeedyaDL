// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Which store a key operation uses, and what a failure of the keyring means.
//!
//! Everything here is pure (no files, no keyring), so every rule is tested on
//! every platform.

use serde::{Deserialize, Serialize};

/// Where keys are kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreKind {
    /// The computer's secure store: the macOS Keychain, the Windows
    /// Credential Manager or the Linux desktop keyring.
    #[default]
    Keyring,
    /// The key file in `MeedyaDL`'s own folder. Linux only.
    File,
}

impl StoreKind {
    /// The store that is not this one.
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::Keyring => Self::File,
            Self::File => Self::Keyring,
        }
    }
}

/// What state the keyring is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyringState {
    /// Running, with a default keyring that is open.
    Ready,
    /// Waiting to be unlocked, or the request to unlock it was refused.
    Locked,
    /// A keyring service is running but has no default keyring to save into.
    NoDefault,
    /// No keyring service could be reached.
    NotRunning,
    /// A keyring service seems to be there but did not answer in time.
    NotAnswering,
    /// Something else went wrong.
    Other,
}

impl KeyringState {
    /// True when there is no keyring a key could be saved in: nothing is
    /// running, or what is running has no default keyring.
    #[must_use]
    pub fn is_missing(self) -> bool {
        matches!(self, Self::NoDefault | Self::NotRunning)
    }

    /// True when the keyring cannot be used and nobody can make it usable by
    /// unlocking it: missing, or not answering.
    #[must_use]
    pub fn is_unavailable(self) -> bool {
        self.is_missing() || self == Self::NotAnswering
    }
}

/// What is being done with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Looking up a saved key.
    Read,
    /// Saving a key.
    Save,
    /// Removing a saved key.
    Delete,
}

/// Why an operation on the keyring failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The keyring is locked. The person is asked to unlock it.
    Locked,
    /// There is no keyring to use. For a save, the settings screen offers the
    /// key file.
    NoKeyring,
    /// The keyring did not answer. For a save, the settings screen offers the
    /// key file.
    NotAnswering,
    /// Any other problem.
    Other,
}

/// What to do next with an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Use the key file. The keyring is not contacted.
    File,
    /// Use the keyring. The key file is not touched.
    Keyring,
    /// Answer a read with "nothing saved".
    NothingSaved,
    /// Report this failure.
    Fail(Failure),
}

/// The routing rules.
///
/// Called first with `keyring_problem` as `None` to pick the store, and again,
/// if the keyring then fails, with the state that failure showed.
///
/// - Chosen store is the file: always the file.
/// - Chosen store is the keyring, and there is no keyring (not running, or no
///   default keyring): a read finds nothing saved; a save or a removal fails,
///   so that nothing is ever claimed to be saved or removed when it was not.
/// - A locked keyring, or one that does not answer, is a failure for every
///   operation.
///
/// No rule moves an operation from the keyring to the file.
#[must_use]
pub fn decide(choice: StoreKind, op: Op, keyring_problem: Option<KeyringState>) -> Route {
    if choice == StoreKind::File {
        return Route::File;
    }
    match keyring_problem {
        None => Route::Keyring,
        Some(state) if state.is_missing() => match op {
            Op::Read => Route::NothingSaved,
            Op::Save | Op::Delete => Route::Fail(Failure::NoKeyring),
        },
        Some(KeyringState::Locked) => Route::Fail(Failure::Locked),
        Some(KeyringState::NotAnswering) => Route::Fail(Failure::NotAnswering),
        Some(_) => Route::Fail(Failure::Other),
    }
}

/// What a named D-Bus error says about the keyring.
///
/// D-Bus is the Linux message system the desktop keyring is reached through.
/// Only names that mean "there is nothing to talk to" count as not running,
/// A time-out is kept apart as "not answering": a keyring may well be there,
/// and may hold keys.
#[cfg(any(target_os = "linux", test))]
#[must_use]
pub fn state_for_dbus_error(name: &str) -> KeyringState {
    match name {
        // No program provides the keyring service on this session.
        "org.freedesktop.DBus.Error.ServiceUnknown"
        | "org.freedesktop.DBus.Error.NameHasNoOwner"
        // The session message bus itself could not be reached or started.
        | "org.freedesktop.DBus.Error.NoServer"
        | "org.freedesktop.DBus.Error.FileNotFound"
        | "org.freedesktop.DBus.Error.NotSupported" => KeyringState::NotRunning,
        "org.freedesktop.Secret.Error.IsLocked" => KeyringState::Locked,
        // Nothing came back in time.
        "org.freedesktop.DBus.Error.NoReply"
        | "org.freedesktop.DBus.Error.Timeout"
        | "org.freedesktop.DBus.Error.TimedOut" => KeyringState::NotAnswering,
        // The bus tried to start a program for the service and could not.
        _ if name.starts_with("org.freedesktop.DBus.Error.Spawn.") => KeyringState::NotRunning,
        _ => KeyringState::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_routing_rule() {
        use Failure as F;
        use KeyringState as S;
        use Op::{Delete, Read, Save};
        use Route as R;
        use StoreKind::{File, Keyring};

        // (chosen store, operation, keyring problem, expected)
        let mut table = Vec::new();
        // The file choice wins whatever the operation and keyring state.
        for op in [Read, Save, Delete] {
            for problem in [
                None,
                Some(S::Ready),
                Some(S::Locked),
                Some(S::NoDefault),
                Some(S::NotRunning),
                Some(S::NotAnswering),
                Some(S::Other),
            ] {
                table.push((File, op, problem, R::File));
            }
            table.push((Keyring, op, None, R::Keyring));
            table.push((Keyring, op, Some(S::Locked), R::Fail(F::Locked)));
            table.push((Keyring, op, Some(S::Other), R::Fail(F::Other)));
            table.push((Keyring, op, Some(S::NotAnswering), R::Fail(F::NotAnswering)));
            // An error from a keyring that looks fine is just an error.
            table.push((Keyring, op, Some(S::Ready), R::Fail(F::Other)));
        }
        for state in [S::NoDefault, S::NotRunning] {
            table.push((Keyring, Read, Some(state), R::NothingSaved));
            table.push((Keyring, Save, Some(state), R::Fail(F::NoKeyring)));
            table.push((Keyring, Delete, Some(state), R::Fail(F::NoKeyring)));
        }
        for (choice, op, problem, expected) in table {
            assert_eq!(
                decide(choice, op, problem),
                expected,
                "{choice:?} {op:?} {problem:?}"
            );
        }
    }

    #[test]
    fn dbus_error_names() {
        for name in [
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.NameHasNoOwner",
            "org.freedesktop.DBus.Error.NoServer",
            "org.freedesktop.DBus.Error.FileNotFound",
            "org.freedesktop.DBus.Error.NotSupported",
            "org.freedesktop.DBus.Error.Spawn.ExecFailed",
        ] {
            assert_eq!(
                state_for_dbus_error(name),
                KeyringState::NotRunning,
                "{name}"
            );
        }
        assert_eq!(
            state_for_dbus_error("org.freedesktop.Secret.Error.IsLocked"),
            KeyringState::Locked
        );
        for name in [
            "org.freedesktop.DBus.Error.NoReply",
            "org.freedesktop.DBus.Error.Timeout",
            "org.freedesktop.DBus.Error.TimedOut",
        ] {
            assert_eq!(
                state_for_dbus_error(name),
                KeyringState::NotAnswering,
                "{name}"
            );
        }
        for name in [
            "org.freedesktop.DBus.Error.AccessDenied",
            "org.freedesktop.DBus.Error.Disconnected",
            "",
        ] {
            assert_eq!(state_for_dbus_error(name), KeyringState::Other, "{name}");
        }
    }
}
