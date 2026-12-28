//! Saved custom-server connections: the list Settings shows as cards, so a
//! server can be switched to and back to without retyping anything. The list
//! is a convenience over the active endpoint settings — using a connection
//! still goes through the same configure commands as typing the address.

use serde::{Deserialize, Serialize};

/// The settings key the saved connections list lives under.
pub const SETTING_KEY: &str = "generation.connections";

/// One saved custom server. The address is the identity: one connection per
/// normalized address, so saving the same server again updates it in place.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedConnection {
    pub address: String,
    /// The API flavor detected when the connection was made.
    pub format: String,
    /// The model chosen on that server, empty until one is picked.
    pub model: String,
    /// The privacy acknowledgment, given once when the connection was saved and
    /// remembered here, so switching back to it never asks again.
    pub acknowledged: bool,
    pub created_at_ms: u64,
}

/// Read a stored list; a corrupt value reads as empty rather than breaking
/// Settings, and the next save overwrites it.
pub fn parse(raw: &str) -> Vec<SavedConnection> {
    serde_json::from_str(raw).unwrap_or_default()
}

pub fn serialize(list: &[SavedConnection]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".to_string())
}

/// Add or replace the connection for an address, keeping its original date.
pub fn upsert(list: &mut Vec<SavedConnection>, connection: SavedConnection) {
    match list.iter_mut().find(|c| c.address == connection.address) {
        Some(existing) => {
            let created = existing.created_at_ms;
            *existing = connection;
            existing.created_at_ms = created;
        }
        None => list.push(connection),
    }
}

/// Remove the connection for an address; whether one was there.
pub fn remove(list: &mut Vec<SavedConnection>, address: &str) -> bool {
    let before = list.len();
    list.retain(|c| c.address != address);
    list.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(address: &str, model: &str) -> SavedConnection {
        SavedConnection {
            address: address.to_string(),
            format: "openai".to_string(),
            model: model.to_string(),
            acknowledged: true,
            created_at_ms: 1,
        }
    }

    #[test]
    fn a_corrupt_list_reads_as_empty() {
        assert!(parse("not json").is_empty());
        assert!(parse("").is_empty());
    }

    #[test]
    fn saving_the_same_address_updates_in_place_and_keeps_the_date() {
        let mut list = vec![connection("https://a.example", "model-one")];
        let mut updated = connection("https://a.example", "model-two");
        updated.created_at_ms = 999;
        upsert(&mut list, updated);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].model, "model-two");
        assert_eq!(list[0].created_at_ms, 1);
    }

    #[test]
    fn different_addresses_accumulate_and_remove_only_their_own() {
        let mut list = Vec::new();
        upsert(&mut list, connection("https://a.example", "m1"));
        upsert(&mut list, connection("https://b.example", "m2"));
        assert_eq!(list.len(), 2);
        assert!(remove(&mut list, "https://a.example"));
        assert!(!remove(&mut list, "https://a.example"));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].address, "https://b.example");
    }

    #[test]
    fn the_list_roundtrips_through_its_stored_form() {
        let list = vec![connection("https://a.example", "m1")];
        assert_eq!(parse(&serialize(&list)), list);
    }
}
