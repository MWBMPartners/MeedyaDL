// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Works out, from a `keyring` error, what state the Linux keyring is in.
//!
//! `keyring` reports several different problems under the same two error
//! kinds, but keeps the underlying `dbus_secret_service` error inside them.
//! Taking that out is what separates "locked" from "no default keyring" from
//! "no keyring at all".

use dbus_secret_service::Error as ServiceError;

use super::route::{state_for_dbus_error, KeyringState};

/// The state a `keyring` error shows. Errors that do not carry a Secret
/// Service error are [`KeyringState::Other`].
#[must_use]
pub fn classify(error: &keyring::Error) -> KeyringState {
    let inner = match error {
        keyring::Error::NoStorageAccess(inner) | keyring::Error::PlatformFailure(inner) => inner,
        _ => return KeyringState::Other,
    };
    inner
        .downcast_ref::<ServiceError>()
        .map_or(KeyringState::Other, classify_service)
}

/// The state a Secret Service error shows.
#[must_use]
pub fn classify_service(error: &ServiceError) -> KeyringState {
    match error {
        // Only looking up the default keyring gives "no result".
        ServiceError::NoResult => KeyringState::NoDefault,
        // `Prompt` is a request to unlock that was dismissed.
        ServiceError::Locked | ServiceError::Prompt => KeyringState::Locked,
        ServiceError::Unavailable => KeyringState::NotRunning,
        ServiceError::Dbus(inner) => inner
            .name()
            .map_or(KeyringState::Other, state_for_dbus_error),
        _ => KeyringState::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_service_error_inside_either_keyring_error() {
        let cases: [(fn() -> ServiceError, KeyringState); 6] = [
            (|| ServiceError::NoResult, KeyringState::NoDefault),
            (|| ServiceError::Locked, KeyringState::Locked),
            (|| ServiceError::Prompt, KeyringState::Locked),
            (|| ServiceError::Unavailable, KeyringState::NotRunning),
            (|| ServiceError::Parse, KeyringState::Other),
            (
                || ServiceError::UnsupportedSecretFormat,
                KeyringState::Other,
            ),
        ];
        for (make, expected) in cases {
            for wrapped in [
                keyring::Error::NoStorageAccess(Box::new(make())),
                keyring::Error::PlatformFailure(Box::new(make())),
            ] {
                assert_eq!(classify(&wrapped), expected, "{wrapped}");
            }
        }
    }

    #[test]
    fn errors_without_a_service_error_inside_are_other() {
        for error in [
            keyring::Error::NoStorageAccess("text".into()),
            keyring::Error::PlatformFailure("text".into()),
            keyring::Error::NoEntry,
        ] {
            assert_eq!(classify(&error), KeyringState::Other);
        }
    }
}
