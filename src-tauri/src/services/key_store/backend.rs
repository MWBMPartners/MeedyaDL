// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! The secure store, behind a trait so the rules can be tested without one.

use super::route::KeyringState;
use super::Account;
use crate::utils::platform::{CURRENT_BUNDLE_IDENTIFIER, OLD_BUNDLE_IDENTIFIER};

/// What a look at the keyring found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The state of the keyring.
    pub state: KeyringState,
    /// Keys it holds, as far as could be seen.
    pub has: Vec<Account>,
    /// True when one of those entries is locked, so reading it would ask the
    /// person to unlock it.
    pub locked_items: bool,
}

impl Probe {
    /// A result that saw no entries.
    #[must_use]
    pub fn state(state: KeyringState) -> Self {
        Self {
            state,
            has: Vec::new(),
            locked_items: false,
        }
    }
}

/// The parts of the secure store that the key store uses.
pub trait Backend: Send + Sync {
    /// The entry where `MeedyaDL` keeps `account`.
    fn entry(&self, account: Account) -> keyring::Result<keyring::Entry>;

    /// The entry used under the identifier `MeedyaDL` had before July 2026.
    fn old_identifier_entry(&self, account: Account) -> keyring::Result<keyring::Entry>;

    /// The entry in the Linux kernel keyring, where earlier Linux builds saved
    /// keys. `None` on other systems.
    fn kernel_entry(&self, account: Account) -> Option<keyring::Result<keyring::Entry>>;

    /// What a failed operation says about the keyring.
    fn state_of(&self, error: &keyring::Error) -> KeyringState;

    /// Looks at the keyring without raising any request to the person.
    fn probe(&self) -> Probe;
}

/// The real secure store of this computer.
pub struct SystemStore;

impl Backend for SystemStore {
    fn entry(&self, account: Account) -> keyring::Result<keyring::Entry> {
        keyring::Entry::new(CURRENT_BUNDLE_IDENTIFIER, account.name())
    }

    fn old_identifier_entry(&self, account: Account) -> keyring::Result<keyring::Entry> {
        keyring::Entry::new(OLD_BUNDLE_IDENTIFIER, account.name())
    }

    #[cfg(target_os = "linux")]
    fn kernel_entry(&self, account: Account) -> Option<keyring::Result<keyring::Entry>> {
        // With no explicit target, this names the kernel key
        // "keyring-rs:{account}@{service}", the same name keyring gave it when
        // the kernel keyring was its default store.
        Some(
            keyring::keyutils::KeyutilsCredential::new_with_target(
                None,
                CURRENT_BUNDLE_IDENTIFIER,
                account.name(),
            )
            .map(|credential| keyring::Entry::new_with_credential(Box::new(credential))),
        )
    }

    #[cfg(not(target_os = "linux"))]
    fn kernel_entry(&self, _account: Account) -> Option<keyring::Result<keyring::Entry>> {
        None
    }

    #[cfg(target_os = "linux")]
    fn state_of(&self, error: &keyring::Error) -> KeyringState {
        super::classify::classify(error)
    }

    #[cfg(not(target_os = "linux"))]
    fn state_of(&self, error: &keyring::Error) -> KeyringState {
        match error {
            keyring::Error::NoStorageAccess(_) => KeyringState::Locked,
            _ => KeyringState::Other,
        }
    }

    #[cfg(target_os = "linux")]
    fn probe(&self) -> Probe {
        super::probe::probe()
    }

    // Elsewhere the store is part of the system and is not looked at ahead of
    // time.
    #[cfg(not(target_os = "linux"))]
    fn probe(&self) -> Probe {
        Probe::state(KeyringState::Ready)
    }
}
