// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Looks at the Linux keyring without ever asking the person for anything.
//!
//! It connects, looks up the default keyring, asks whether it is locked and
//! searches for `MeedyaDL`'s entries. None of those can raise a request to
//! unlock. It reads no key values.

use std::collections::HashMap;
use std::time::Duration;

use dbus_secret_service::{EncryptionType, SecretService};

use super::backend::Probe;
use super::classify::classify_service;
use super::route::KeyringState;
use super::Account;
use crate::utils::platform::CURRENT_BUNDLE_IDENTIFIER;

/// How long to wait for the session message bus to answer.
const CONNECT_WAIT: Duration = Duration::from_secs(3);

/// What the keyring looks like now.
#[must_use]
pub fn probe() -> Probe {
    // `Plain` is enough: no secret is sent or received here.
    let service =
        match SecretService::connect_with_connection_timeout(EncryptionType::Plain, CONNECT_WAIT) {
            Ok(service) => service,
            Err(e) => {
                log::debug!("Keyring check: could not connect: {e}");
                return Probe::state(classify_service(&e));
            }
        };

    let state = match service
        .get_collection_by_alias("default")
        .and_then(|keyring| keyring.is_locked())
    {
        Ok(false) => KeyringState::Ready,
        Ok(true) => KeyringState::Locked,
        Err(e) => {
            log::debug!("Keyring check: no usable default keyring: {e}");
            classify_service(&e)
        }
    };

    let mut found = Probe::state(state);
    // Searching a keyring that is not there, or not answering, only waits
    // again.
    if matches!(state, KeyringState::NotRunning | KeyringState::NotAnswering) {
        return found;
    }
    for account in Account::ALL {
        // The attributes `keyring` gives every item it saves.
        let attributes = HashMap::from([
            ("service", CURRENT_BUNDLE_IDENTIFIER),
            ("username", account.name()),
        ]);
        match service.search_items(attributes) {
            Ok(items) => {
                if !items.locked.is_empty() {
                    found.locked_items = true;
                }
                if !(items.locked.is_empty() && items.unlocked.is_empty()) {
                    found.has.push(account);
                }
            }
            Err(e) => {
                log::debug!("Keyring check: could not search: {e}");
                // Not knowing what is there is not "ready".
                found.state = match classify_service(&e) {
                    KeyringState::Ready => KeyringState::Other,
                    other => other,
                };
                break;
            }
        }
    }
    found
}
