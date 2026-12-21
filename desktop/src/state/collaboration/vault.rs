//! Every server API key shares one keyring item, so the system keyring asks at
//! most once per launch however many servers are connected. Keys stay out of
//! SQLite; this process keeps the decoded item in memory after the first read.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

const ITEM: &str = "server:keys";
const REFUSED: &str = "Keyring access was not allowed. Click Sync now to try again, \
     or update the API key in Connections.";
const MISSING: &str = "No saved API key. Use Connect server… to enter it again.";

pub(super) trait Keyring {
    fn find(&self, id: &str) -> Result<Option<String>, String>;
    fn set(&self, id: &str, value: &str) -> Result<(), String>;
    fn delete(&self, id: &str) -> Result<(), String>;
}

#[cfg_attr(test, allow(dead_code))]
struct System;

impl Keyring for System {
    fn find(&self, id: &str) -> Result<Option<String>, String> {
        storage::find_secret(id)
    }
    fn set(&self, id: &str, value: &str) -> Result<(), String> {
        storage::set_secret(id, value)
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        storage::delete_secret(id)
    }
}

#[derive(Default)]
pub(super) struct Vault {
    keys: Option<BTreeMap<String, String>>,
    /// Set after a refused prompt. No further prompts until `retry`.
    refused: bool,
    /// Accounts whose per-account item from an earlier build was looked up.
    checked: BTreeSet<String>,
}

impl Vault {
    const fn new() -> Self {
        Self {
            keys: None,
            refused: false,
            checked: BTreeSet::new(),
        }
    }

    fn load(&mut self, ring: &dyn Keyring) -> Result<&mut BTreeMap<String, String>, String> {
        if self.refused {
            return Err(REFUSED.into());
        }
        if self.keys.is_none() {
            let Ok(raw) = ring.find(ITEM) else {
                self.refused = true;
                return Err(REFUSED.into());
            };
            // Only this module writes the item. An unreadable value holds no
            // usable key, so the next save replaces it.
            let keys = raw.and_then(|raw| serde_json::from_str(&raw).ok());
            self.keys = Some(keys.unwrap_or_default());
        }
        Ok(self.keys.as_mut().expect("loaded keys"))
    }

    fn save(&mut self, ring: &dyn Keyring, keys: BTreeMap<String, String>) -> Result<(), String> {
        let raw = serde_json::to_string(&keys).map_err(|_| "Cannot encode server keys.")?;
        ring.set(ITEM, &raw)?;
        self.keys = Some(keys);
        Ok(())
    }

    pub fn get(&mut self, ring: &dyn Keyring, account: &str) -> Result<String, String> {
        if let Some(key) = self.load(ring)?.get(account) {
            return Ok(key.clone());
        }
        // Move a key saved by an earlier build into the shared item, asking once.
        if !self.checked.insert(account.to_owned()) {
            return Err(MISSING.into());
        }
        let key = ring.find(account).ok().flatten().ok_or(MISSING)?;
        let mut next = self.keys.clone().unwrap_or_default();
        next.insert(account.to_owned(), key.clone());
        if self.save(ring, next.clone()).is_ok() {
            let _ = ring.delete(account);
        } else {
            self.keys = Some(next);
        }
        Ok(key)
    }

    pub fn set(&mut self, ring: &dyn Keyring, account: &str, key: &str) -> Result<(), String> {
        self.retry();
        let keys = self.load(ring)?;
        if keys.get(account).is_some_and(|k| k == key) {
            return Ok(());
        }
        let mut next = keys.clone();
        next.insert(account.to_owned(), key.to_owned());
        self.save(ring, next)?;
        let _ = ring.delete(account);
        Ok(())
    }

    pub fn swap(
        &mut self,
        ring: &dyn Keyring,
        account: &str,
        key: &str,
    ) -> Result<Option<String>, String> {
        self.retry();
        let keys = self.load(ring)?;
        let shared_previous = keys.get(account).cloned();
        // Only consult the legacy per-account entry when the shared item lacks the account.
        // If that read fails, keep the entry: deleting a key we could not read would lose it.
        let legacy = shared_previous.is_none().then(|| ring.find(account));
        let legacy_unreadable = matches!(legacy, Some(Err(_)));
        let previous = shared_previous
            .clone()
            .or_else(|| legacy.and_then(|found| found.ok().flatten()));
        if shared_previous.as_deref() == Some(key) {
            return Ok(previous);
        }
        let mut next = keys.clone();
        next.insert(account.to_owned(), key.to_owned());
        self.save(ring, next)?;
        if !legacy_unreadable {
            let _ = ring.delete(account);
        }
        Ok(previous)
    }

    pub fn remove(&mut self, ring: &dyn Keyring, account: &str) -> Result<(), String> {
        self.retry();
        let keys = self.load(ring)?;
        if keys.contains_key(account) {
            let mut next = keys.clone();
            next.remove(account);
            self.save(ring, next)?;
        }
        ring.delete(account)
    }

    pub fn remove_if(
        &mut self,
        ring: &dyn Keyring,
        account: &str,
        key: &str,
    ) -> Result<(), String> {
        self.retry();
        let keys = self.load(ring)?;
        if keys.get(account).is_none_or(|current| current != key) {
            return Ok(());
        }
        let mut next = keys.clone();
        next.remove(account);
        // Leave any legacy per-account entry alone: `swap` only keeps one when it could not
        // read it, and that entry is then the user's previous key, not the token removed here.
        self.save(ring, next)
    }

    pub fn replace_if(
        &mut self,
        ring: &dyn Keyring,
        account: &str,
        from: &str,
        to: &str,
    ) -> Result<(), String> {
        self.retry();
        let keys = self.load(ring)?;
        if keys.get(account).is_none_or(|current| current != from) {
            return Ok(());
        }
        let mut next = keys.clone();
        next.insert(account.to_owned(), to.to_owned());
        self.save(ring, next)?;
        let _ = ring.delete(account);
        Ok(())
    }

    pub fn retry(&mut self) {
        self.refused = false;
        self.checked.clear();
    }
}

static VAULT: Mutex<Vault> = Mutex::new(Vault::new());
static RETRY: AtomicBool = AtomicBool::new(false);

/// Callers hold the lock across a prompt so concurrent syncs wait for one answer.
fn with<T>(job: impl FnOnce(&mut Vault) -> T) -> T {
    let mut vault = VAULT.lock().unwrap_or_else(PoisonError::into_inner);
    if RETRY.swap(false, Ordering::Relaxed) {
        vault.retry();
    }
    job(&mut vault)
}

/// The system keyring in the app. Test builds use a process-local map instead,
/// so `cargo test` never reads or writes the developer's real keyring item
/// (on macOS that would ask for the login password for the installed app's
/// `server:keys` item).
#[cfg(not(test))]
fn ring() -> &'static dyn Keyring {
    &System
}

#[cfg(test)]
fn ring() -> &'static dyn Keyring {
    static RING: MemoryRing = MemoryRing(Mutex::new(BTreeMap::new()));
    &RING
}

#[cfg(test)]
struct MemoryRing(Mutex<BTreeMap<String, String>>);

#[cfg(test)]
impl Keyring for MemoryRing {
    fn find(&self, id: &str) -> Result<Option<String>, String> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned())
    }
    fn set(&self, id: &str, value: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_owned(), value.to_owned());
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        Ok(())
    }
}

pub(super) fn get(account: &str) -> Result<String, String> {
    if cfg!(windows) {
        return Err("Enter the API key again in Connect server.".into());
    }
    with(|v| v.get(ring(), account))
}

pub(super) fn set(account: &str, key: &str) -> Result<(), String> {
    with(|v| v.set(ring(), account, key))
}

pub(super) fn swap(account: &str, key: &str) -> Result<Option<String>, String> {
    with(|v| v.swap(ring(), account, key))
}

#[cfg(test)]
pub(super) fn put_in_ring_for_test(account: &str, key: &str) {
    let raw = serde_json::to_string(&BTreeMap::from([(account.to_owned(), key.to_owned())]))
        .expect("encode test ring");
    ring().set(ITEM, &raw).expect("write test ring");
}

pub(super) fn remove(account: &str) -> Result<(), String> {
    with(|v| v.remove(ring(), account))
}

pub(super) fn remove_if(account: &str, key: &str) -> Result<(), String> {
    with(|v| v.remove_if(ring(), account, key))
}

pub(super) fn replace_if(account: &str, from: &str, to: &str) -> Result<(), String> {
    with(|v| v.replace_if(ring(), account, from, to))
}

/// Never blocks: a background job may be holding the lock over a prompt.
pub(super) fn retry() {
    RETRY.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        items: RefCell<BTreeMap<String, String>>,
        reads: RefCell<Vec<String>>,
        writes: RefCell<usize>,
        refuse: RefCell<bool>,
    }

    impl Keyring for Fake {
        fn find(&self, id: &str) -> Result<Option<String>, String> {
            self.reads.borrow_mut().push(id.into());
            if *self.refuse.borrow() {
                return Err("cancelled".into());
            }
            Ok(self.items.borrow().get(id).cloned())
        }
        fn set(&self, id: &str, value: &str) -> Result<(), String> {
            *self.writes.borrow_mut() += 1;
            self.items.borrow_mut().insert(id.into(), value.into());
            Ok(())
        }
        fn delete(&self, id: &str) -> Result<(), String> {
            self.items.borrow_mut().remove(id);
            Ok(())
        }
    }

    #[test]
    fn every_connection_shares_one_keyring_read_per_launch() {
        let ring = Fake::default();
        let mut vault = Vault::new();
        for (account, key) in [("server:a", "key-a"), ("server:b", "key-b")] {
            vault.set(&ring, account, key).unwrap();
        }
        assert_eq!(ring.items.borrow().len(), 1, "one item holds every key");

        let mut launch = Vault::new();
        ring.reads.borrow_mut().clear();
        for _ in 0..3 {
            assert_eq!(launch.get(&ring, "server:a").unwrap(), "key-a");
            assert_eq!(launch.get(&ring, "server:b").unwrap(), "key-b");
        }
        assert_eq!(*ring.reads.borrow(), [ITEM]);
    }

    #[test]
    fn a_refused_prompt_is_not_repeated_or_overwritten_until_the_user_retries() {
        let ring = Fake::default();
        Vault::new().set(&ring, "server:a", "key-a").unwrap();
        *ring.refuse.borrow_mut() = true;
        ring.reads.borrow_mut().clear();

        let mut vault = Vault::new();
        assert_eq!(vault.get(&ring, "server:a").unwrap_err(), REFUSED);
        assert_eq!(vault.get(&ring, "server:b").unwrap_err(), REFUSED);
        assert_eq!(ring.reads.borrow().len(), 1);

        // A new key cannot replace an item this launch could not read.
        assert!(vault.set(&ring, "server:b", "key-b").is_err());
        assert_eq!(*ring.writes.borrow(), 1);

        *ring.refuse.borrow_mut() = false;
        vault.retry();
        assert_eq!(vault.get(&ring, "server:a").unwrap(), "key-a");
    }

    #[test]
    fn keys_from_earlier_builds_move_into_the_shared_item_once() {
        let ring = Fake::default();
        ring.items
            .borrow_mut()
            .insert("server:old".into(), "old-key".into());
        let mut vault = Vault::new();
        assert_eq!(vault.get(&ring, "server:old").unwrap(), "old-key");
        assert!(!ring.items.borrow().contains_key("server:old"));
        assert!(vault.get(&ring, "server:gone").is_err());
        assert!(vault.get(&ring, "server:gone").is_err());
        let lookups = |id| ring.reads.borrow().iter().filter(|r| *r == id).count();
        assert_eq!(
            lookups("server:gone"),
            1,
            "missing old items are asked once"
        );

        ring.reads.borrow_mut().clear();
        assert_eq!(Vault::new().get(&ring, "server:old").unwrap(), "old-key");
        assert_eq!(*ring.reads.borrow(), [ITEM]);
    }

    #[test]
    fn forgetting_one_server_keeps_the_others() {
        let ring = Fake::default();
        let mut vault = Vault::new();
        vault.set(&ring, "server:a", "key-a").unwrap();
        vault.set(&ring, "server:b", "key-b").unwrap();
        vault.remove(&ring, "server:a").unwrap();
        let mut launch = Vault::new();
        assert!(launch.get(&ring, "server:a").is_err());
        assert_eq!(launch.get(&ring, "server:b").unwrap(), "key-b");
    }

    #[test]
    fn remove_if_only_forgets_the_exact_token() {
        let ring = Fake::default();
        let mut vault = Vault::new();
        vault.set(&ring, "server:a", "old-token").unwrap();
        vault.set(&ring, "server:a", "new-token").unwrap();
        vault.remove_if(&ring, "server:a", "old-token").unwrap();
        assert_eq!(vault.get(&ring, "server:a").unwrap(), "new-token");
        vault.remove_if(&ring, "server:a", "new-token").unwrap();
        assert!(Vault::new().get(&ring, "server:a").is_err());
    }

    #[test]
    fn swap_returns_the_previous_token_atomically() {
        let ring = Fake::default();
        let mut vault = Vault::new();
        vault.set(&ring, "server:a", "old-token").unwrap();
        assert_eq!(
            vault.swap(&ring, "server:a", "new-token").unwrap(),
            Some("old-token".into())
        );
        assert_eq!(vault.get(&ring, "server:a").unwrap(), "new-token");
        assert_eq!(
            vault.swap(&ring, "server:a", "newer-token").unwrap(),
            Some("new-token".into())
        );
        assert_eq!(vault.swap(&ring, "server:b", "b-token").unwrap(), None);
    }

    #[test]
    fn swap_falls_back_to_the_legacy_per_account_entry_in_memory_ring() {
        let ring = MemoryRing(Mutex::new(BTreeMap::new()));
        let account = "server:legacy";
        ring.set(account, "legacy-token").unwrap();
        let mut vault = Vault::new();
        assert_eq!(
            vault.swap(&ring, account, "new-token").unwrap(),
            Some("legacy-token".into())
        );
        assert!(ring.find(account).unwrap().is_none());
        assert_eq!(vault.get(&ring, account).unwrap(), "new-token");
    }

    #[test]
    fn swap_keeps_a_legacy_entry_it_could_not_read() {
        /// Reads of the shared item succeed; reads of the legacy per-account entry fail.
        struct LegacyRefused(Fake);
        impl Keyring for LegacyRefused {
            fn find(&self, id: &str) -> Result<Option<String>, String> {
                if id == ITEM {
                    self.0.find(id)
                } else {
                    Err("cancelled".into())
                }
            }
            fn set(&self, id: &str, value: &str) -> Result<(), String> {
                self.0.set(id, value)
            }
            fn delete(&self, id: &str) -> Result<(), String> {
                self.0.delete(id)
            }
        }
        let ring = LegacyRefused(Fake::default());
        ring.0
            .items
            .borrow_mut()
            .insert("server:legacy".into(), "legacy-token".into());
        let mut vault = Vault::new();
        assert_eq!(
            vault.swap(&ring, "server:legacy", "new-token").unwrap(),
            None
        );
        assert_eq!(
            ring.0
                .items
                .borrow()
                .get("server:legacy")
                .map(String::as_str),
            Some("legacy-token"),
            "an unreadable legacy entry must not be deleted"
        );
        // Cleaning up the abandoned token after a cancelled sign-in keeps it too.
        vault
            .remove_if(&ring, "server:legacy", "new-token")
            .unwrap();
        assert_eq!(
            ring.0.items.borrow().get("server:legacy").cloned(),
            Some("legacy-token".to_owned())
        );
    }

    #[test]
    fn replace_if_only_restores_when_the_entry_holds_the_stale_token() {
        let ring = Fake::default();
        let mut vault = Vault::new();
        vault.set(&ring, "server:a", "saved-token").unwrap();
        vault.set(&ring, "server:a", "stale-token").unwrap();
        vault
            .replace_if(&ring, "server:a", "stale-token", "saved-token")
            .unwrap();
        assert_eq!(vault.get(&ring, "server:a").unwrap(), "saved-token");

        vault.set(&ring, "server:a", "newer-token").unwrap();
        vault
            .replace_if(&ring, "server:a", "stale-token", "saved-token")
            .unwrap();
        assert_eq!(vault.get(&ring, "server:a").unwrap(), "newer-token");
    }
}
