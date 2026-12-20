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

pub(super) fn get(account: &str) -> Result<String, String> {
    if cfg!(windows) {
        return Err("Enter the API key again in Connect server.".into());
    }
    with(|v| v.get(&System, account))
}

pub(super) fn set(account: &str, key: &str) -> Result<(), String> {
    with(|v| v.set(&System, account, key))
}

pub(super) fn remove(account: &str) -> Result<(), String> {
    with(|v| v.remove(&System, account))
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
}
