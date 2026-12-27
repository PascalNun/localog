//! API keys for custom generation endpoints, kept in the operating system's
//! credential store (accepted design: DECISIONS.md, 27 December 2026).
//!
//! LocaLog creates and reads its own item — service "localog", account derived
//! from the endpoint host — through the keyring crate, which maps to macOS
//! Keychain Services, Windows Credential Manager, and the Secret Service on
//! Linux. The key is never written to settings, artifacts, logs, or job
//! provenance, and no error message ever contains it.

use keyring::Entry;

/// The credential-store service name for LocaLog's own items.
const SERVICE: &str = "localog";

/// The account for an endpoint: its host, so each host keeps its own key.
/// Port and path are dropped.
fn account_for(endpoint: &str) -> &str {
    endpoint
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split(['/', ':'])
        .next()
        .unwrap_or(endpoint)
}

fn entry(endpoint: &str) -> Result<Entry, String> {
    Entry::new(SERVICE, account_for(endpoint)).map_err(|error| error.to_string())
}

/// Store a key for an endpoint, replacing any previous one.
pub fn save(endpoint: &str, key: &str) -> Result<(), String> {
    entry(endpoint)?
        .set_password(key)
        .map_err(|error| error.to_string())
}

/// Load the key for an endpoint; `Ok(None)` when none was ever stored.
pub fn load(endpoint: &str) -> Result<Option<String>, String> {
    match entry(endpoint)?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Delete the key for an endpoint; a missing item is not an error.
pub fn delete(endpoint: &str) -> Result<(), String> {
    match entry(endpoint)?.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// Harness-only lookup: the environment can name a different keychain item
/// (LOCALOG_PROVIDER_KEY_SERVICE / LOCALOG_PROVIDER_KEY_ACCOUNT); otherwise
/// the app's own convention is used. The key is never printed.
#[cfg(test)]
pub fn load_for_harness(endpoint: &str) -> Option<String> {
    if let (Ok(service), Ok(account)) = (
        std::env::var("LOCALOG_PROVIDER_KEY_SERVICE"),
        std::env::var("LOCALOG_PROVIDER_KEY_ACCOUNT"),
    ) {
        return Entry::new(&service, &account).ok()?.get_password().ok();
    }
    load(endpoint).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::account_for;

    #[test]
    fn account_is_the_endpoint_host() {
        assert_eq!(
            account_for("https://tenant.example.com/api/beta/openai"),
            "tenant.example.com"
        );
        assert_eq!(account_for("http://192.168.1.20:11434"), "192.168.1.20");
        assert_eq!(account_for("https://host.example:8443/v1"), "host.example");
    }

    /// Roundtrip through the real OS store with a dummy value; ignored because
    /// it writes a real (dummy) keychain item. Run:
    /// cargo test --lib credentials -- --ignored --nocapture
    #[test]
    #[ignore]
    fn roundtrip_through_the_os_store() {
        let endpoint = "https://roundtrip.invalid";
        super::save(endpoint, "dummy-not-a-real-key").unwrap();
        assert_eq!(
            super::load(endpoint).unwrap().as_deref(),
            Some("dummy-not-a-real-key")
        );
        super::delete(endpoint).unwrap();
        assert_eq!(super::load(endpoint).unwrap(), None);
    }
}
