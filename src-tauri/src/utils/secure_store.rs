// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Plain wording for failures of the computer's secure store.
//!
//! `MeedyaDL` keeps keys in the macOS Keychain, the Windows Credential
//! Manager or, on Linux, the desktop's keyring (Secret Service), all through
//! the `keyring` crate; on Linux the person can choose a key file instead
//! (`services::key_store`, which words a locked or missing Linux keyring
//! itself). The crate's own error text is technical ("Platform
//! secure storage failure: DBus error: ..."), so it goes to the log and the
//! person is shown one of the sentences below.

/// Logs a secure-store error and returns the message to show for it.
///
/// `action` completes the sentence "`MeedyaDL` could not ...", for example
/// "save the key". It must never contain a secret value.
///
/// The error is logged through its `Display` text only. `keyring` leaves the
/// stored value out of that text; its `Debug` form can include the raw bytes
/// (`Error::BadEncoding`), so it is never used here.
pub fn describe_keyring_error(action: &str, err: &keyring::Error) -> String {
    log::warn!("Secure store error (could not {action}): {err}");
    describe_for(action, err, cfg!(target_os = "linux"))
}

/// The wording behind [`describe_keyring_error`], with the platform passed in
/// so both versions can be tested on any machine. The raw error is never part
/// of the returned text.
fn describe_for(action: &str, err: &keyring::Error, on_linux: bool) -> String {
    match err {
        // On Linux this covers a locked keyring, a dismissed unlock prompt
        // and also a Secret Service with no default keyring: keyring 3.6.3
        // reports the last one as `NoStorageAccess`, because looking up the
        // default collection finds nothing.
        keyring::Error::NoStorageAccess(_) if on_linux => format!(
            "MeedyaDL could not {action} because your computer's secure store is locked, \
             refused access or has no default keyring yet. Unlock it and try again. On Linux \
             this is usually the Login keyring (GNOME Passwords and Keys) or KWallet. If you \
             have no default keyring, create one there first."
        ),
        keyring::Error::NoStorageAccess(_) => format!(
            "MeedyaDL could not {action} because your computer's secure store is locked or \
             refused access. Unlock it and try again."
        ),
        // On Linux this is what a missing Secret Service looks like, but also
        // any other failed request to one that is running (for example, a
        // prompt dismissed while a new item was being saved), so the sentence
        // does not claim to know which happened.
        keyring::Error::PlatformFailure(_) if on_linux => format!(
            "MeedyaDL could not {action} because your desktop's keyring is not running or did \
             not complete the request. On Linux, MeedyaDL keeps keys in your desktop's keyring, \
             such as GNOME Keyring or KWallet, which must be installed, running and unlocked, \
             with a default keyring created."
        ),
        keyring::Error::PlatformFailure(_) => format!(
            "MeedyaDL could not {action} because your computer's secure store reported a \
             problem. Try again."
        ),
        _ => format!("MeedyaDL could not {action}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text standing in for the technical detail inside a keyring error.
    const RAW: &str = "raw-backend-detail";

    fn no_access() -> keyring::Error {
        keyring::Error::NoStorageAccess(RAW.into())
    }

    fn platform_failure() -> keyring::Error {
        keyring::Error::PlatformFailure(RAW.into())
    }

    #[test]
    fn locked_store_elsewhere() {
        assert_eq!(
            describe_for("save the key", &no_access(), false),
            "MeedyaDL could not save the key because your computer's secure store is locked \
             or refused access. Unlock it and try again."
        );
    }

    #[test]
    fn locked_store_on_linux_names_the_keyring() {
        let text = describe_for("save the key", &no_access(), true);
        assert!(text.starts_with("MeedyaDL could not save the key because"));
        assert!(text.contains("Login keyring (GNOME Passwords and Keys) or KWallet."));
        assert!(text.contains("no default keyring"));
        assert!(text.ends_with('.'));
        assert!(!text.contains(RAW));
    }

    #[test]
    fn platform_failure_elsewhere() {
        assert_eq!(
            describe_for("save the key", &platform_failure(), false),
            "MeedyaDL could not save the key because your computer's secure store reported a \
             problem. Try again."
        );
    }

    #[test]
    fn platform_failure_on_linux_explains_the_keyring() {
        let text = describe_for("save the key", &platform_failure(), true);
        assert!(text.starts_with("MeedyaDL could not save the key because"));
        assert!(text.contains("installed, running and unlocked"));
        assert!(text.contains("default keyring"));
        assert!(text.ends_with('.'));
        assert!(!text.contains(RAW));
    }

    #[test]
    fn other_errors_get_the_short_sentence_on_both_platforms() {
        let errors = [
            keyring::Error::NoEntry,
            keyring::Error::BadEncoding(RAW.as_bytes().to_vec()),
            keyring::Error::Invalid(RAW.to_string(), RAW.to_string()),
            keyring::Error::TooLong(RAW.to_string(), 1),
        ];
        for err in &errors {
            for on_linux in [false, true] {
                assert_eq!(
                    describe_for("read the saved key", err, on_linux),
                    "MeedyaDL could not read the saved key."
                );
            }
        }
    }

    /// Guards the feature list in `Cargo.toml`: the default store must be one
    /// that keeps keys until they are deleted, not one that forgets them at
    /// restart (the Linux kernel keyring) or at exit (keyring's mock store).
    #[test]
    fn default_store_keeps_keys_until_deleted() {
        let persistence = keyring::default::default_credential_builder().persistence();
        assert!(matches!(
            persistence,
            keyring::credential::CredentialPersistence::UntilDelete
        ));
    }

    /// Creating an entry does not contact the Secret Service, so this runs on
    /// a machine that has none.
    #[cfg(target_os = "linux")]
    #[test]
    fn default_entry_uses_secret_service() {
        let entry =
            keyring::Entry::new("com.meedyasuite.meedyadl.ci-test", "type-check").expect("entry");
        assert!(entry
            .get_credential()
            .downcast_ref::<keyring::secret_service::SsCredential>()
            .is_some());
    }

    /// Needs a running, unlocked Secret Service with a default keyring. The
    /// "Secret Service check (Linux)" step in `ci.yml` provides one.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs an unlocked Secret Service; run by the CI Secret Service check"]
    fn linux_secret_service_round_trip() {
        let entry =
            keyring::Entry::new("com.meedyasuite.meedyadl.ci-test", "round-trip").expect("entry");
        let value = uuid::Uuid::new_v4().to_string();
        entry.set_password(&value).expect("save");
        // A second entry, so the value has to come back from the store.
        let again =
            keyring::Entry::new("com.meedyasuite.meedyadl.ci-test", "round-trip").expect("entry");
        let read = again.get_password();
        again.delete_credential().expect("delete");
        assert_eq!(read.expect("read"), value);
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }

    /// Must be run with `DBUS_SESSION_BUS_ADDRESS` pointing nowhere, as the
    /// CI step does; with a working Secret Service it fails.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs DBUS_SESSION_BUS_ADDRESS pointing nowhere; run by the CI Secret Service check"]
    fn linux_secret_service_absent_fails_quickly() {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = keyring::Entry::new("com.meedyasuite.meedyadl.ci-test", "absent")
                .and_then(|entry| entry.get_password());
            let _ = sender.send(result);
        });
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the secure store did not answer within 10 seconds");
        assert!(
            matches!(result, Err(keyring::Error::PlatformFailure(_))),
            "expected a platform failure with no Secret Service"
        );
    }
}
