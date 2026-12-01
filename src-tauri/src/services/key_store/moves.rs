// Copyright (c) 2024-2026 MeedyaSuite
// Licensed under the MIT License. See LICENSE file in the project root.
//
//! Moving keys: between the keyring and the key file, and from where earlier
//! versions saved them.
//!
//! A move between the two stores goes in this order, so that a key is never
//! only in a place that is not being read:
//!
//! 1. Look at every key in both stores. If any has two different values,
//!    change nothing and ask the person which to keep.
//! 2. Remove the keyring's copy of every key recorded as removed while the
//!    file was in use, and take it off the record once it is gone. Going into
//!    the keyring, a failure here gives the move up, so the key cannot come
//!    back.
//! 3. Copy each key into the new store and read it back. If that fails,
//!    remove the copies just made.
//! 4. Remember the new store as the chosen one.
//! 5. Remove each old copy, and an emptied key file.

use serde::Serialize;

use super::route::{KeyringState, Op, StoreKind};
use super::{choice, Account, Env, Event, KeyError, KeyRef, Pending};
use crate::services::bundle_migration::{self, KeyMove};

/// What a move did.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct MoveReport {
    /// The chosen store afterwards.
    pub store: StoreKind,
    /// Keys now in the new store.
    pub moved: Vec<KeyRef>,
    /// Keys whose copies differ. When there are any, nothing was changed.
    pub conflicts: Vec<KeyRef>,
    /// The keyring could not be reached, so anything saved there stays there.
    pub left_in_keyring: bool,
    /// Keys moved whose old copy could not be removed.
    pub left_behind: Vec<KeyRef>,
}

/// Who asked for a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    /// The person, in Settings.
    Person,
    /// `MeedyaDL` at start-up.
    Startup,
}

/// The words used for a store in the activity log.
fn store_words(store: StoreKind) -> &'static str {
    match store {
        StoreKind::Keyring => "your keyring",
        StoreKind::File => "MeedyaDL's key file",
    }
}

/// "a, b and c".
fn list(accounts: &[KeyRef]) -> String {
    let words: Vec<&str> = accounts.iter().map(|k| k.label).collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => (*last).to_string(),
        None => String::new(),
    }
}

impl Env {
    /// A failure during a move, in words, ending by saying nothing changed.
    fn move_failure(&self, store: StoreKind, error: &keyring::Error) -> KeyError {
        const ACTION: &str = "move your keys";
        let failure = match (store, error) {
            // The key file's own message is already a sentence.
            (StoreKind::File, keyring::Error::PlatformFailure(message)) => {
                KeyError::file(message.to_string())
            }
            (StoreKind::File, _) => {
                KeyError::file("MeedyaDL could not use the key file.".to_string())
            }
            (StoreKind::Keyring, e) => self
                .store_failure(Op::Save, ACTION, e)
                .unwrap_or_else(|| KeyError::no_keyring_to_save(ACTION)),
        };
        failure.nothing_changed()
    }

    /// The value `store` holds for `account`, if any.
    fn look(&self, store: StoreKind, account: Account) -> keyring::Result<Option<String>> {
        match self
            .entry_in(store, account)
            .and_then(|entry| entry.get_password())
        {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Saves `value` in `store` and reads it back.
    fn put_and_check(
        &self,
        store: StoreKind,
        account: Account,
        value: &str,
    ) -> Result<(), KeyError> {
        self.entry_in(store, account)
            .and_then(|entry| entry.set_password(value))
            .map_err(|e| self.move_failure(store, &e))?;
        match self.look(store, account) {
            Ok(Some(saved)) if saved == value => Ok(()),
            Ok(_) => Err(KeyError::other(format!(
                "MeedyaDL could not move your keys because a key read back from {} did not \
                 match.",
                store_words(store)
            ))
            .nothing_changed()),
            Err(e) => Err(self.move_failure(store, &e)),
        }
    }

    /// Removes copies made by a move that is being given up.
    fn undo(&self, store: StoreKind, made: &[Account]) {
        for account in made {
            let removed = self
                .entry_in(store, *account)
                .and_then(|entry| entry.delete_credential());
            if let Err(e) = removed {
                log::debug!(
                    "Could not remove a copy of {} again: {e}",
                    account.log_label()
                );
            }
        }
    }

    /// Removes the old copy of a moved key, if it still holds what was moved.
    fn remove_old_copy(&self, store: StoreKind, account: Account, moved: &str) -> bool {
        match store {
            StoreKind::File => self
                .file
                .remove_if_equals(account.name(), moved)
                .unwrap_or(false),
            StoreKind::Keyring => match self.look(store, account) {
                Ok(None) => true,
                Ok(Some(now)) if now == moved => matches!(
                    self.entry_in(store, account)
                        .and_then(|entry| entry.delete_credential()),
                    Ok(()) | Err(keyring::Error::NoEntry)
                ),
                _ => false,
            },
        }
    }

    /// The keys recorded as removed while the file is the chosen store.
    ///
    /// A record found while the keyring is chosen is out of date (a move
    /// could not clear it), so it is cleared and not acted on: the keyring's
    /// copy may have been saved since.
    fn recorded_removals(&self, current: StoreKind) -> Result<Vec<Account>, KeyError> {
        let recorded: Vec<Account> = self
            .file
            .removals()
            .map_err(|e| KeyError::file(e).nothing_changed())?
            .iter()
            .filter_map(|name| Account::from_name(name))
            .collect();
        if current == StoreKind::File {
            return Ok(recorded);
        }
        for account in recorded {
            self.forget_removal(account);
        }
        Ok(Vec::new())
    }

    /// Takes `account` off the record of removed keys.
    fn forget_removal(&self, account: Account) {
        if let Err(e) = self.file.forget_removal(account.name()) {
            log::warn!("{e}");
        }
    }

    /// Removes the keyring's copy of a removed key, and takes it off the
    /// record once the keyring no longer has it.
    fn apply_removal(&self, account: Account) -> keyring::Result<()> {
        if self.look(StoreKind::Keyring, account)?.is_some() {
            match self.backend.entry(account)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(e) => return Err(e),
            }
            if self.look(StoreKind::Keyring, account)?.is_some() {
                return Err(keyring::Error::PlatformFailure(
                    "the removed key is still there".into(),
                ));
            }
        }
        self.forget_removal(account);
        Ok(())
    }

    /// Moves every key into `target` and chooses it, at the person's request.
    /// `leave_unreadable` is described at [`super::switch_to`].
    pub(super) fn switch_to(
        &self,
        target: StoreKind,
        leave_unreadable: bool,
    ) -> Result<MoveReport, KeyError> {
        if !self.on_linux {
            return Err(KeyError::other(
                "On this computer MeedyaDL always keeps keys in the system's secure store.",
            ));
        }
        let report = self.move_all(target, Trigger::Person, leave_unreadable)?;
        // Keys an earlier version left behind can now be moved too.
        let waiting = self.memory().old_keys_waiting;
        if report.conflicts.is_empty() && waiting {
            self.move_kernel_keys();
        }
        Ok(report)
    }

    fn move_all(
        &self,
        target: StoreKind,
        trigger: Trigger,
        leave_unreadable: bool,
    ) -> Result<MoveReport, KeyError> {
        self.memory().cache.clear();
        let current = self.choice()?.store;
        let source = target.other();

        if target == StoreKind::Keyring && self.backend.probe().state.is_missing() {
            return Err(
                KeyError::no_keyring_to_save("move your keys into the keyring").nothing_changed(),
            );
        }

        let removed = self.recorded_removals(current)?;
        // The person agreed to leave what cannot be read, and the keyring is
        // not answering at all: do not wait on it key by key.
        let leave_keyring = leave_unreadable
            && source == StoreKind::Keyring
            && self.backend.probe().state == KeyringState::NotAnswering;

        // Step 1: look.
        let mut report = MoveReport {
            store: target,
            ..MoveReport::default()
        };
        // (account, value to move, already in the new store)
        let mut plan: Vec<(Account, String, bool)> = Vec::new();
        let mut differing: Vec<Account> = Vec::new();
        report.left_in_keyring = leave_keyring;
        for account in Account::ALL {
            // A removed key is never copied, in either direction.
            if leave_keyring || removed.contains(&account) {
                continue;
            }
            let value = match self.look(source, account) {
                Ok(Some(value)) => value,
                Ok(None) => continue,
                // Leaving a keyring that is not there, or one the person
                // agreed to leave unanswered: nothing can be read.
                Err(e)
                    if source == StoreKind::Keyring
                        && match self.backend.state_of(&e) {
                            KeyringState::NotAnswering => leave_unreadable,
                            state => state.is_missing(),
                        } =>
                {
                    report.left_in_keyring = true;
                    continue;
                }
                Err(e) => return Err(self.move_failure(source, &e)),
            };
            match self.look(target, account) {
                Ok(None) => plan.push((account, value, false)),
                Ok(Some(there)) if there == value => plan.push((account, value, true)),
                Ok(Some(_)) => differing.push(account),
                Err(e) => return Err(self.move_failure(target, &e)),
            }
        }
        if !differing.is_empty() {
            report.store = current;
            report.conflicts = differing.iter().copied().map(KeyRef::from).collect();
            self.memory().pending = Some(Pending {
                target,
                accounts: differing,
            });
            return Ok(report);
        }

        // Step 2: what was removed in the file goes from the keyring too.
        for account in removed {
            if leave_keyring {
                break;
            }
            if let Err(e) = self.apply_removal(account) {
                if target == StoreKind::Keyring {
                    return Err(self.move_failure(StoreKind::Keyring, &e));
                }
                // The file stays chosen, so the record stays for next time.
                log::warn!(
                    "Could not remove the keyring's copy of {}: {e}",
                    account.log_label()
                );
                if !self.backend.state_of(&e).is_unavailable() {
                    report.left_behind.push(KeyRef::from(account));
                }
            }
        }

        // Step 3: copy and check.
        let mut made = Vec::new();
        for (account, value, there) in &plan {
            if *there {
                continue;
            }
            made.push(*account);
            if let Err(e) = self.put_and_check(target, *account, value) {
                self.undo(target, &made);
                return Err(e);
            }
        }

        // Step 4: choose. Choosing the file by hand while a keyring is there
        // to use means it stays chosen until the person changes it.
        let keep_file = target == StoreKind::File
            && trigger == Trigger::Person
            && !self.backend.probe().state.is_unavailable();
        let chosen = choice::Choice {
            store: target,
            keep_file,
        };
        if let Err(e) = choice::save(&self.file, chosen) {
            self.undo(target, &made);
            return Err(KeyError::file(e).nothing_changed());
        }
        self.memory().pending = None;

        // Step 5: remove the old copies.
        for (account, value, _) in &plan {
            report.moved.push(KeyRef::from(*account));
            if !self.remove_old_copy(source, *account, value) {
                log::warn!(
                    "Moved {}, but could not remove the old copy",
                    account.log_label()
                );
                report.left_behind.push(KeyRef::from(*account));
            }
        }
        if source == StoreKind::File {
            if let Err(e) = self.file.delete_if_empty() {
                log::warn!("{e}");
            }
        }
        self.memory().cache.clear();
        self.say(Event::Activity(format!(
            "MeedyaDL now keeps keys in {}.",
            store_words(target)
        )));
        Ok(report)
    }

    /// Keeps the copy of `account` in `keep` by writing it over the other one,
    /// then finishes the waiting move once nothing differs.
    pub(super) fn resolve(
        &self,
        account: Account,
        keep: StoreKind,
    ) -> Result<MoveReport, KeyError> {
        let waiting = self.memory().pending.clone();
        let Some(mut waiting) = waiting.filter(|p| p.accounts.contains(&account)) else {
            return Err(KeyError::other(
                "There is nothing to choose for that key any more.",
            ));
        };
        self.memory().cache.clear();
        let value = self
            .look(keep, account)
            .map_err(|e| self.move_failure(keep, &e))?;
        // If the kept copy has gone since, there is nothing to write; the move
        // below then takes what is there.
        if let Some(value) = value {
            self.put_and_check(keep.other(), account, &value)?;
        }
        waiting.accounts.retain(|a| *a != account);
        if waiting.accounts.is_empty() {
            self.memory().pending = None;
            return self.switch_to(waiting.target, false);
        }
        let report = MoveReport {
            store: self.choice()?.store,
            conflicts: waiting.accounts.iter().copied().map(KeyRef::from).collect(),
            ..MoveReport::default()
        };
        self.memory().pending = Some(waiting);
        Ok(report)
    }

    /// The first job after the app starts.
    pub(super) fn startup(&self, move_old_identifier_keys: bool) {
        if move_old_identifier_keys {
            self.move_old_identifier_keys();
        }
        if self.on_linux {
            self.move_kernel_keys();
            self.move_into_a_keyring_that_has_appeared();
        }
    }

    /// Copies keys saved under the identifier used before July 2026 into the
    /// store in use. The old copies are left where they are.
    fn move_old_identifier_keys(&self) {
        let store = match self.choice() {
            Ok(chosen) => chosen.store,
            Err(e) => {
                log::warn!("Keys under the earlier identifier were not copied: {e}");
                return;
            }
        };
        for account in Account::ALL {
            let copied = self
                .backend
                .old_identifier_entry(account)
                .and_then(|old| Ok((old, self.entry_in(store, account)?)))
                .map_err(|e| format!("could not open the entry: {e}"))
                .and_then(|(old, new)| bundle_migration::copy_old_identifier_key(&old, &new));
            match copied {
                Ok(true) => self.say(Event::Activity(format!(
                    "First-launch migration from legacy app identifier '{}': migrated {}.",
                    crate::utils::platform::OLD_BUNDLE_IDENTIFIER,
                    account.log_label()
                ))),
                Ok(false) => {}
                Err(e) => log::warn!(
                    "Could not copy {} from the earlier identifier (it may need entering \
                     again): {e}",
                    account.log_label()
                ),
            }
        }
    }

    /// Moves keys that earlier Linux builds saved in the kernel keyring (which
    /// is emptied at restart) into the store in use.
    ///
    /// Only keys the kernel still holds can be found. It runs at every start.
    /// A locked desktop keyring may ask to be unlocked, as it always has here:
    /// the keys would be lost at the next restart otherwise.
    fn move_kernel_keys(&self) {
        let store = match self.choice() {
            Ok(chosen) => chosen.store,
            Err(e) => {
                log::warn!("Keys in the kernel keyring were not moved: {e}");
                return;
            }
        };
        let removed = match store {
            StoreKind::File => self.file.removals().unwrap_or_default(),
            StoreKind::Keyring => Vec::new(),
        };
        let mut waiting = false;
        for account in Account::ALL {
            let label = account.log_label();
            let from = match self.backend.kernel_entry(account) {
                None => continue,
                Some(Ok(entry)) => entry,
                Some(Err(e)) => {
                    log::warn!("Could not look for {label} in the Linux kernel keyring: {e}");
                    continue;
                }
            };
            match from.get_password() {
                Ok(_) => {}
                Err(keyring::Error::NoEntry) => continue,
                Err(e) => {
                    log::debug!("Could not look in the kernel keyring for {label}: {e}");
                    continue;
                }
            }
            if removed.iter().any(|name| name == account.name()) {
                // Removed in the file since: it must not come back.
                if let Err(e) = from.delete_credential() {
                    log::warn!("Could not remove {label} from the kernel keyring: {e}");
                }
                continue;
            }
            if store == StoreKind::Keyring && self.backend.probe().state.is_missing() {
                log::warn!("{label} is waiting in the kernel keyring: there is no keyring yet");
                waiting = true;
                continue;
            }
            let to = match self.entry_in(store, account) {
                Ok(entry) => entry,
                Err(e) => {
                    log::warn!("Could not open the new place for {label}: {e}");
                    waiting = true;
                    continue;
                }
            };
            match bundle_migration::move_key(&from, &to) {
                KeyMove::Nothing => {}
                KeyMove::Moved => log::info!("Moved {label} out of the kernel keyring"),
                KeyMove::AlreadyThere => {
                    log::info!("{label} was already saved; removed the kernel keyring copy");
                }
                KeyMove::Failed(reason) => {
                    log::warn!(
                        "Could not move {label} out of the kernel keyring ({reason}); it will \
                         be tried again at the next start if the kernel still holds the key"
                    );
                    waiting = true;
                }
            }
        }
        let mut memory = self.memory();
        memory.old_keys_waiting = waiting;
        memory.cache.clear();
    }

    /// At start-up: if the file was chosen because there was no usable
    /// keyring, and an unlocked keyring is there now, moves any keys into it,
    /// removes from it what was removed since, and chooses it again. This
    /// happens also when the file holds no keys.
    ///
    /// Nothing is done that would ask the person to unlock anything: the
    /// keyring must be open, and so must every entry of ours in it. Otherwise
    /// it is tried again at the next start.
    fn move_into_a_keyring_that_has_appeared(&self) {
        match self.choice() {
            Ok(chosen) if chosen.store == StoreKind::File && !chosen.keep_file => {}
            _ => return,
        }
        let found = self.backend.probe();
        if found.state != KeyringState::Ready || found.locked_items {
            log::info!(
                "The key file stays in use for now: no unlocked keyring ({:?})",
                found.state
            );
            return;
        }
        match self.move_all(StoreKind::Keyring, Trigger::Startup, false) {
            Ok(report) if !report.conflicts.is_empty() => self.say(Event::Notice(format!(
                "Your keyring and MeedyaDL's key file hold different copies of {}, so \
                 MeedyaDL has not moved your keys. Choose which to keep in Settings > \
                 Advanced.",
                list(&report.conflicts)
            ))),
            Ok(report) if !report.moved.is_empty() => self.say(Event::Notice(format!(
                "MeedyaDL moved {} from its key file into your keyring.",
                list(&report.moved)
            ))),
            Ok(_) => {}
            Err(e) => self.say(Event::Activity(format!(
                "{e} MeedyaDL will try again the next time it starts."
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_read_as_english() {
        let refs: Vec<KeyRef> = Account::ALL.into_iter().map(KeyRef::from).collect();
        assert_eq!(list(&refs[..1]), "your MusicKit private key");
        assert_eq!(
            list(&refs[..2]),
            "your MusicKit private key and the Apple Music web player key"
        );
        assert_eq!(
            list(&refs),
            "your MusicKit private key, the Apple Music web player key and the developer \
             tools marker"
        );
    }
}
