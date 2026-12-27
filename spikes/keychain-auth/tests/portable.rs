//! Portable checks: no network, no keychain, no local tools required.

use localog_keychain_auth_spike::{KeychainError, authorization_header, get, read_macos, route};

#[test]
fn route_appends_to_a_base_with_a_path_prefix() {
    // The shape a hosted OpenAI-compatible API behind a path prefix needs:
    // the configured address stops before /v1, the route supplies it.
    assert_eq!(
        route("https://tenant.example/api/beta/openai", "/v1/models"),
        "https://tenant.example/api/beta/openai/v1/models"
    );
    assert_eq!(
        route("https://tenant.example/api/beta/openai", "/v1/chat/completions"),
        "https://tenant.example/api/beta/openai/v1/chat/completions"
    );
}

#[test]
fn route_trims_trailing_slashes() {
    assert_eq!(
        route("https://host.example/", "/v1/models"),
        "https://host.example/v1/models"
    );
    assert_eq!(
        route("http://192.168.1.20:11434", "/api/version"),
        "http://192.168.1.20:11434/api/version"
    );
}

#[test]
fn authorization_header_is_a_bearer_header() {
    assert_eq!(authorization_header("key"), "Bearer key");
}

#[test]
fn an_empty_service_name_is_refused_before_any_keychain_access() {
    // Portable on every platform: the refusal happens before the platform
    // check and before any command is run.
    assert!(matches!(
        read_macos("", None),
        Err(KeychainError::ReadFailed(_))
    ));
    assert!(matches!(
        read_macos("   ", None),
        Err(KeychainError::ReadFailed(_))
    ));
}

#[test]
fn a_transport_error_never_contains_the_key() {
    // Loopback port 9 refuses instantly; nothing external is contacted. The
    // key travels only in a header, so no error string may contain it.
    let key = "spike-secret-that-must-not-leak";
    let result = get("http://127.0.0.1:9", "/v1/models", Some(key));
    let error = result.expect_err("port 9 refuses connections");
    assert!(
        !error.contains(key),
        "transport error leaked the key: {error}"
    );
}

#[test]
fn keychain_error_messages_are_stable_and_secret_free() {
    assert_eq!(
        KeychainError::NotFound.to_string(),
        "no keychain item with that service name"
    );
    assert_eq!(
        KeychainError::UnsupportedPlatform.to_string(),
        "this study reads the macOS keychain only"
    );
}
