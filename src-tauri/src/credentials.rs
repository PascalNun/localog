//! API keys for custom generation endpoints, kept in the operating system's
//! credential store (accepted design: DECISIONS.md, 27 December 2026).
//!
//! LocaLog creates and reads its own item — service "localog", account derived
//! from the endpoint host. On macOS the item lives in the login keychain with
//! a user-presence rule, so every read asks for Touch ID or the device
//! passcode through the OS's own biometric sheet; Windows and Linux use the
//! keyring crate's native stores (Credential Manager, Secret Service),
//! protected at session level. The key is never written to settings,
//! artifacts, logs, or job provenance, and no error message ever contains it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The credential-store service name for LocaLog's own items.
const SERVICE: &str = "localog";

/// Keys read so far this run, by account. Every read from the OS store can
/// raise an OS prompt — on macOS a biometric sheet, and again whenever the
/// accessing binary changed, which dev builds do constantly — and the key
/// lives in process memory while the app uses it anyway. Reading at most once
/// per endpoint per run keeps the prompts to one per app launch at most; save
/// and delete update the cache so a changed key is never stale. At rest the
/// OS store remains the only copy.
fn cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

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

#[cfg(target_os = "macos")]
mod platform {
    //! macOS: the login keychain, written through Security.framework directly
    //! so items carry a user-presence rule — each read asks for Touch ID or
    //! the device passcode (biometry or password, both work), shown in the
    //! OS's own sheet rather than a password dialog.

    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework::passwords::{
        delete_generic_password_options, generic_password, set_generic_password_options,
    };
    use security_framework::passwords_options::{AccessControlOptions, PasswordOptions};

    use super::{SERVICE, account_for};

    /// errSecItemNotFound.
    const ITEM_NOT_FOUND: i32 = -25300;

    fn options(endpoint: &str) -> PasswordOptions {
        PasswordOptions::new_generic_password(SERVICE, account_for(endpoint))
    }

    /// Unlock while the device is unlocked, this device only (the key never
    /// syncs to other devices), and require user presence on every read.
    fn user_presence() -> Result<SecAccessControl, String> {
        SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
            AccessControlOptions::USER_PRESENCE.bits(),
        )
        .map_err(|error| error.to_string())
    }

    pub fn save(endpoint: &str, key: &str) -> Result<(), String> {
        // SecItemAdd refuses a duplicate, so replace: delete first (a missing
        // item is not an error), then add with the user-presence rule.
        let _ = delete_generic_password_options(options(endpoint));
        let mut opts = options(endpoint);
        opts.set_access_control(user_presence()?);
        set_generic_password_options(key.as_bytes(), opts).map_err(|error| error.to_string())
    }

    pub fn load(endpoint: &str) -> Result<Option<String>, String> {
        match generic_password(options(endpoint)) {
            Ok(bytes) => {
                let key = String::from_utf8(bytes).map_err(|error| error.to_string())?;
                // Re-save so items created before the user-presence rule
                // existed gain the biometric prompt; re-adding is silent and
                // keeps the key in the same login keychain.
                save(endpoint, &key)?;
                Ok(Some(key))
            }
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn delete(endpoint: &str) -> Result<(), String> {
        match delete_generic_password_options(options(endpoint)) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    //! Windows and Linux: the keyring crate's native stores — Credential
    //! Manager and Secret Service — which the OS protects at session level.

    use keyring::Entry;

    use super::{SERVICE, account_for};

    fn entry(endpoint: &str) -> Result<Entry, String> {
        Entry::new(SERVICE, account_for(endpoint)).map_err(|error| error.to_string())
    }

    pub fn save(endpoint: &str, key: &str) -> Result<(), String> {
        entry(endpoint)?
            .set_password(key)
            .map_err(|error| error.to_string())
    }

    pub fn load(endpoint: &str) -> Result<Option<String>, String> {
        match entry(endpoint)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn delete(endpoint: &str) -> Result<(), String> {
        match entry(endpoint)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Store a key for an endpoint, replacing any previous one.
pub fn save(endpoint: &str, key: &str) -> Result<(), String> {
    platform::save(endpoint, key)?;
    cache()
        .lock()
        .expect("credential cache lock")
        .insert(account_for(endpoint).to_string(), Some(key.to_string()));
    Ok(())
}

/// Load the key for an endpoint; `Ok(None)` when none was ever stored.
pub fn load(endpoint: &str) -> Result<Option<String>, String> {
    let account = account_for(endpoint).to_string();
    if let Some(cached) = cache().lock().expect("credential cache lock").get(&account) {
        return Ok(cached.clone());
    }
    let loaded = platform::load(endpoint)?;
    cache()
        .lock()
        .expect("credential cache lock")
        .insert(account, loaded.clone());
    Ok(loaded)
}

/// Delete the key for an endpoint; a missing item is not an error.
pub fn delete(endpoint: &str) -> Result<(), String> {
    platform::delete(endpoint)?;
    cache()
        .lock()
        .expect("credential cache lock")
        .remove(account_for(endpoint));
    Ok(())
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
        return keyring::Entry::new(&service, &account)
            .ok()?
            .get_password()
            .ok();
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
    /// it writes a real (dummy) keychain item — and on macOS each read asks
    /// for Touch ID or the passcode. Run:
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
