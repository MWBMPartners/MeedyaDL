// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! What can go wrong with a saved key, in words for the person.

/// The kind of failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyErrorKind {
    /// The keyring is locked, or the request to unlock it was refused.
    Locked,
    /// There is no keyring to use (Linux).
    NoKeyring,
    /// The Linux keyring did not answer.
    NotAnswering,
    /// The secure store has not answered in time.
    Busy,
    /// The key file, or the remembered choice, could not be used.
    File,
    /// Anything else.
    Other,
}

/// A failed key operation. Its text is a plain sentence that never contains a
/// key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError {
    /// The kind of failure.
    pub kind: KeyErrorKind,
    message: String,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for KeyError {}

impl KeyError {
    /// The Linux keyring is locked. `action` completes "`MeedyaDL` could not
    /// ...".
    #[must_use]
    pub fn locked(action: &str) -> Self {
        Self {
            kind: KeyErrorKind::Locked,
            message: format!(
                "MeedyaDL could not {action} because your keyring is locked, or the request to \
                 unlock it was refused. Unlock it (usually the Login keyring or KWallet) and \
                 try again."
            ),
        }
    }

    /// There is no keyring to save into.
    #[must_use]
    pub fn no_keyring_to_save(action: &str) -> Self {
        Self {
            kind: KeyErrorKind::NoKeyring,
            message: format!(
                "MeedyaDL could not {action} because this computer has no desktop keyring it \
                 can use. Set one up, or choose to save keys in a file, in Settings > Advanced."
            ),
        }
    }

    /// There is no keyring to remove a key from. Never says the key is gone.
    #[must_use]
    pub fn no_keyring_to_remove(action: &str) -> Self {
        Self {
            kind: KeyErrorKind::NoKeyring,
            message: format!(
                "MeedyaDL could not {action} because your desktop keyring is not running or has \
                 no default keyring, so a key saved there may still be there. Start or set up \
                 the keyring, or choose where keys are saved in Settings > Advanced."
            ),
        }
    }

    /// The Linux keyring did not answer a save or a read.
    #[must_use]
    pub fn not_answering(action: &str) -> Self {
        Self {
            kind: KeyErrorKind::NotAnswering,
            message: format!(
                "MeedyaDL could not {action} because your keyring did not answer. Try again, \
                 or choose where keys are saved in Settings > Advanced."
            ),
        }
    }

    /// The Linux keyring did not answer a removal. Never says the key is gone.
    #[must_use]
    pub fn not_answering_to_remove(action: &str) -> Self {
        Self {
            kind: KeyErrorKind::NotAnswering,
            message: format!(
                "MeedyaDL could not {action} because your keyring did not answer, so a key \
                 saved there may still be there. Try again, or choose where keys are saved in \
                 Settings > Advanced."
            ),
        }
    }

    /// The secure store has not answered. `on_linux` picks the name the
    /// person knows it by.
    #[must_use]
    pub fn busy(on_linux: bool) -> Self {
        let message = if on_linux {
            "MeedyaDL is still waiting for your keyring. If it is asking to be unlocked, \
             unlock it, then try again."
        } else {
            "MeedyaDL is still waiting for your computer's secure store. If it is asking for \
             permission or to be unlocked, answer it, then try again."
        };
        Self {
            kind: KeyErrorKind::Busy,
            message: message.to_string(),
        }
    }

    /// A problem with the key file or the remembered choice. `message` is
    /// already a sentence.
    #[must_use]
    pub fn file(message: String) -> Self {
        log::warn!("Key file problem: {message}");
        Self {
            kind: KeyErrorKind::File,
            message,
        }
    }

    /// The same failure, for a move that was given up: the message also says
    /// that nothing was changed.
    #[must_use]
    pub fn nothing_changed(mut self) -> Self {
        self.message.push_str(" Nothing was changed.");
        self
    }

    /// Any other problem. `message` is already a sentence.
    #[must_use]
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            kind: KeyErrorKind::Other,
            message: message.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_is_a_plain_whole_sentence() {
        for error in [
            KeyError::locked("save the key"),
            KeyError::no_keyring_to_save("save the key"),
            KeyError::no_keyring_to_remove("remove the key"),
            KeyError::busy(true),
            KeyError::busy(false),
            KeyError::not_answering("save the key"),
            KeyError::not_answering_to_remove("remove the key"),
        ] {
            let text = error.to_string();
            assert!(text.starts_with("MeedyaDL "), "{text}");
            assert!(text.ends_with('.'), "{text}");
            assert!(!text.contains("D-Bus"), "{text}");
        }
        assert!(!KeyError::no_keyring_to_remove("remove the key")
            .to_string()
            .contains("was removed"));
    }
}
