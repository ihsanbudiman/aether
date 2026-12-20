//! Blocking workspace API for background workers and a serializable queue per link.
#![forbid(unsafe_code)]

mod client;
mod delta;
mod queue;

pub use client::{Client, Error, origin};
pub use queue::{Choice, Conflict, Operation, PendingSave, Queue};

use shared::{SharedItem, VersionedItem};
use uuid::Uuid;

fn valid_id(id: &str) -> bool {
    Uuid::try_parse(id).is_ok_and(|uuid| !uuid.is_nil() && uuid.to_string() == id)
}

fn check_item(id: &str, item: &SharedItem) -> Result<(), String> {
    if item.id != id {
        return Err("Invalid workspace item ID.".into());
    }
    item.validate()
}

fn check_entry(entry: &VersionedItem) -> Result<(), String> {
    if !valid_id(&entry.id) || entry.version == 0 {
        return Err("Invalid workspace item version or ID.".into());
    }
    if let Some(item) = &entry.item {
        check_item(&entry.id, item)?;
    }
    Ok(())
}
