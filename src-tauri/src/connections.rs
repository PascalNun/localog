//! Saved custom-server connections: the list Settings shows as cards, so a
//! server can be switched to and back to without retyping anything. The list
//! is a convenience over the active endpoint settings — using a connection
//! still goes through the same configure commands as typing the address.

use serde::{Deserialize, Serialize};

/// The settings key the saved connections list lives under.
pub const SETTING_KEY: &str = "generation.connections";

/// One saved custom server. A connection is identified by its address and
/// model together, so the same server can be saved once per model — switching
/// between models on one server means switching between its cards. The id is
/// for the interface's list keys and deletion.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedConnection {
    #[serde(default = "new_id")]
    pub id: String,
    pub address: String,
    /// The API flavor detected when the connection was made.
    pub format: String,
    /// The model chosen on that server; empty for a connection saved before a
    /// model was picked, which the next model choice replaces.
    pub model: String,
    /// The privacy acknowledgment, given once when the connection was saved and
    /// remembered here, so switching back to it never asks again.
    pub acknowledged: bool,
    pub created_at_ms: u64,
}

pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Read a stored list; a corrupt value reads as empty rather than breaking
/// Settings, and the next save overwrites it.
pub fn parse(raw: &str) -> Vec<SavedConnection> {
    serde_json::from_str(raw).unwrap_or_default()
}

pub fn serialize(list: &[SavedConnection]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".to_string())
}

/// Add or replace the connection for an address and model, keeping its
/// original date and id. Saving a model replaces the model-less placeholder
/// the same address may have been saved with, so a fresh connection becomes
/// one card rather than two.
pub fn upsert(list: &mut Vec<SavedConnection>, connection: SavedConnection) {
    if !connection.model.is_empty() {
        list.retain(|c| !(c.address == connection.address && c.model.is_empty()));
    }
    match list
        .iter_mut()
        .find(|c| c.address == connection.address && c.model == connection.model)
    {
        Some(existing) => {
            let created = existing.created_at_ms;
            let id = existing.id.clone();
            *existing = connection;
            existing.created_at_ms = created;
            existing.id = id;
        }
        None => list.push(connection),
    }
}

/// Remove the connection with this id; the removed connection, when there was one.
pub fn remove(list: &mut Vec<SavedConnection>, id: &str) -> Option<SavedConnection> {
    let at = list.iter().position(|c| c.id == id)?;
    Some(list.remove(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(address: &str, model: &str) -> SavedConnection {
        SavedConnection {
            id: new_id(),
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
    fn an_old_entry_without_an_id_still_reads() {
        let old = r#"[{"address":"https://a.example","format":"openai","model":"m","acknowledged":true,"createdAtMs":1}]"#;
        let list = parse(old);
        assert_eq!(list.len(), 1);
        assert!(!list[0].id.is_empty());
    }

    #[test]
    fn saving_the_same_address_and_model_updates_in_place() {
        let mut list = vec![connection("https://a.example", "model-one")];
        let id = list[0].id.clone();
        let mut updated = connection("https://a.example", "model-one");
        updated.created_at_ms = 999;
        upsert(&mut list, updated);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].created_at_ms, 1);
        assert_eq!(list[0].id, id);
    }

    #[test]
    fn the_same_server_saves_once_per_model() {
        let mut list = Vec::new();
        upsert(&mut list, connection("https://a.example", "sol"));
        upsert(&mut list, connection("https://a.example", "luna"));
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn a_model_choice_replaces_the_model_less_placeholder() {
        let mut list = vec![connection("https://a.example", "")];
        upsert(&mut list, connection("https://a.example", "sol"));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].model, "sol");
    }

    #[test]
    fn remove_takes_the_id_and_returns_the_connection() {
        let mut list = vec![connection("https://a.example", "sol")];
        let id = list[0].id.clone();
        let removed = remove(&mut list, &id).expect("present");
        assert_eq!(removed.address, "https://a.example");
        assert!(list.is_empty());
        assert!(remove(&mut list, &id).is_none());
    }

    #[test]
    fn the_list_roundtrips_through_its_stored_form() {
        let list = vec![connection("https://a.example", "m1")];
        assert_eq!(parse(&serialize(&list)), list);
    }
}
