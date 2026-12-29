//! API keys for custom generation endpoints, kept in the operating system's
//! credential store (accepted design: DECISIONS.md, 27 December 2026).
//!
//! LocaLog creates and reads its own item — service "localog", account derived
//! from the endpoint host — through the keyring crate's native store on every
//! platform (Keychain Services on macOS, Credential Manager on Windows, Secret
//! Service on Linux), protected at session level. Biometric-gated items (Touch
//! ID on every read) were measured impossible in ad-hoc-signed dev builds; the
//! opt-in `biometric-keychain` Cargo feature prepares that path for signed,
//! entitled release builds — see PLAN.md. Dev builds keep the keyring path. The
//! key is never written to settings, artifacts, logs, or job provenance, and no
//! error message ever contains it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The credential-store service name for LocaLog's own items.
const SERVICE: &str = "localog";

/// Keys read so far this run, by account. Every read from the OS store can
/// raise an OS prompt — on macOS a keychain authorization dialog, and again
/// whenever the accessing binary changed, which dev builds do constantly —
/// and the key lives in process memory while the app uses it anyway. Reading
/// at most once per endpoint per run keeps the prompts to one per app launch
/// at most; save and delete update the cache so a changed key is never stale.
/// At rest the OS store remains the only copy.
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

#[cfg(all(target_os = "macos", feature = "biometric-keychain"))]
mod platform {
    //! macOS release builds with the `biometric-keychain` feature: new items
    //! live in the data-protection keychain with a user-presence rule. The
    //! file-based login item is a read-only fallback for keys saved by the
    //! default keyring path; loading never migrates or writes either item.

    use core_foundation::base::{CFGetTypeID, CFRelease, CFType, CFTypeRef, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::data::{CFData, CFDataRef};
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::string::{CFString, CFStringRef};
    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework::passwords_options::AccessControlOptions;
    use security_framework_sys::base::{
        errSecDuplicateItem, errSecItemNotFound, errSecParam, errSecSuccess,
    };
    use security_framework_sys::item::{
        kSecAttrAccessControl, kSecAttrAccount, kSecAttrService, kSecClass,
        kSecClassGenericPassword, kSecReturnData, kSecUseDataProtectionKeychain, kSecValueData,
    };
    use security_framework_sys::keychain_item::{SecItemAdd, SecItemCopyMatching, SecItemDelete};

    use super::{SERVICE, account_for};

    #[derive(Clone, Copy)]
    enum Store {
        Protected,
        Login,
    }

    type Status = i32;
    type SecResult<T> = Result<T, Status>;

    fn cf_string(constant: CFStringRef) -> CFString {
        // SAFETY: Security.framework's key constants are process-lifetime
        // CFStrings; wrapping with the get rule balances their retain count.
        unsafe { CFString::wrap_under_get_rule(constant) }
    }

    fn text(value: &str) -> CFType {
        CFString::from(value).into_CFType()
    }

    fn boolean(value: bool) -> CFType {
        CFBoolean::from(value).into_CFType()
    }

    fn bytes(value: &[u8]) -> CFType {
        CFData::from_buffer(value).into_CFType()
    }

    fn base_query(endpoint: &str, store: Store) -> Vec<(CFString, CFType)> {
        let mut query = vec![
            (
                cf_string(unsafe { kSecClass }),
                cf_string(unsafe { kSecClassGenericPassword }).into_CFType(),
            ),
            (cf_string(unsafe { kSecAttrService }), text(SERVICE)),
            (
                cf_string(unsafe { kSecAttrAccount }),
                text(account_for(endpoint)),
            ),
        ];
        if matches!(store, Store::Protected) {
            query.push((
                cf_string(unsafe { kSecUseDataProtectionKeychain }),
                boolean(true),
            ));
        }
        query
    }

    fn dictionary(query: &[(CFString, CFType)]) -> CFDictionary<CFString, CFType> {
        CFDictionary::from_CFType_pairs(query)
    }

    fn user_presence() -> SecResult<SecAccessControl> {
        SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
            AccessControlOptions::USER_PRESENCE.bits(),
        )
        .map_err(|error| error.code())
    }

    fn add_protected(endpoint: &str, value: &[u8]) -> SecResult<()> {
        let mut query = base_query(endpoint, Store::Protected);
        query.push((
            cf_string(unsafe { kSecAttrAccessControl }),
            user_presence()?.into_CFType(),
        ));
        query.push((cf_string(unsafe { kSecValueData }), bytes(value)));
        let query = dictionary(&query);
        let status = unsafe { SecItemAdd(query.as_concrete_TypeRef(), std::ptr::null_mut()) };
        if status == errSecSuccess {
            Ok(())
        } else {
            Err(status)
        }
    }

    fn read(endpoint: &str, store: Store) -> SecResult<Option<Vec<u8>>> {
        let mut query = base_query(endpoint, store);
        query.push((cf_string(unsafe { kSecReturnData }), boolean(true)));
        let query = dictionary(&query);
        let mut result: CFTypeRef = std::ptr::null();
        let status = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut result) };
        if status == errSecItemNotFound {
            return Ok(None);
        }
        if status != errSecSuccess {
            return Err(status);
        }
        if result.is_null() {
            return Err(errSecParam);
        }
        if unsafe { CFGetTypeID(result) } != CFData::type_id() {
            unsafe { CFRelease(result) };
            return Err(errSecParam);
        }
        let data = unsafe { CFData::wrap_under_create_rule(result as CFDataRef) };
        Ok(Some(data.bytes().to_vec()))
    }

    fn delete_item(endpoint: &str, store: Store) -> SecResult<()> {
        let query = dictionary(&base_query(endpoint, store));
        let status = unsafe { SecItemDelete(query.as_concrete_TypeRef()) };
        if status == errSecSuccess || status == errSecItemNotFound {
            Ok(())
        } else {
            Err(status)
        }
    }

    fn error(operation: &str, status: Status) -> String {
        // Status codes are safe to show; never format a query or its value,
        // either of which could contain the credential.
        format!("{operation} failed (macOS Security framework status {status})")
    }

    fn decode(value: Vec<u8>) -> Result<String, String> {
        String::from_utf8(value).map_err(|_| "stored credential is not valid UTF-8".to_string())
    }

    fn read_login(endpoint: &str) -> Result<Option<String>, String> {
        match read(endpoint, Store::Login) {
            Ok(Some(value)) => decode(value).map(Some),
            Ok(None) => Ok(None),
            Err(status) => Err(error("read login credential", status)),
        }
    }

    fn replace_protected(endpoint: &str, key: &str) -> Result<(), String> {
        // A duplicate means the first add did not change the old item. Read
        // its value before replacing only the protected item; the legacy
        // login item is deliberately not deleted or rewritten here.
        let backup = read(endpoint, Store::Protected)
            .map_err(|status| error("read protected credential backup", status))?
            .ok_or_else(|| "protected credential disappeared before replacement".to_string())?;
        delete_item(endpoint, Store::Protected)
            .map_err(|status| error("replace protected credential", status))?;
        if let Err(status) = add_protected(endpoint, key.as_bytes()) {
            return match add_protected(endpoint, &backup) {
                Ok(()) => Err(error(
                    "add replacement protected credential; previous value restored",
                    status,
                )),
                Err(restore_status) => Err(format!(
                    "add replacement protected credential failed (status {status}); restore previous value failed (status {restore_status})"
                )),
            };
        }
        Ok(())
    }

    pub fn save(endpoint: &str, key: &str) -> Result<(), String> {
        match add_protected(endpoint, key.as_bytes()) {
            Ok(()) => Ok(()),
            Err(status) if status == errSecDuplicateItem => replace_protected(endpoint, key),
            Err(status) => Err(error("add protected credential", status)),
        }
    }

    pub fn load(endpoint: &str) -> Result<Option<String>, String> {
        match read(endpoint, Store::Protected) {
            Ok(Some(value)) => decode(value).map(Some),
            // Fall back only when no protected item exists. An authentication
            // or entitlement error must not bypass a protected item's ACL.
            Ok(None) => read_login(endpoint),
            Err(status) => Err(error("read protected credential", status)),
        }
    }

    pub fn delete(endpoint: &str) -> Result<(), String> {
        // If protected deletion fails, leave the login fallback untouched so
        // an explicit delete cannot destroy the only readable copy.
        delete_item(endpoint, Store::Protected)
            .map_err(|status| error("delete protected credential", status))?;
        delete_item(endpoint, Store::Login)
            .map_err(|status| error("delete login credential", status))
    }
}

#[cfg(all(target_os = "macos", not(feature = "biometric-keychain")))]
mod platform {
    //! macOS: the keyring crate's Keychain Services store. Biometric-gated
    //! items (Touch ID on every read) were measured impossible here: both the
    //! login keychain and the data-protection keychain refuse access-control
    //! items from an ad-hoc-signed build ("a required entitlement is not
    //! present"). They need a signed, entitled release bundle — see PLAN.md.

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
    /// it writes a real (dummy) keychain item and may raise an OS prompt. Run:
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
