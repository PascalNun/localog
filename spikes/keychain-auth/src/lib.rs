//! Keychain-backed bearer-token study for the custom generation endpoint.
//!
//! Evidence for the deferred design noted in the production provider
//! (`normalize_endpoint` in `src-tauri/src/provider.rs`): an API key for a
//! hosted endpoint belongs in the operating system's credential store, is read
//! at request time and travels as a Bearer header — never in settings, never
//! in a URL, never in an artifact. This crate is an isolated study, not
//! production architecture, and it makes no product decision.

use std::fmt::{Display, Formatter};
use std::process::Command;
use std::time::Duration;

/// Why a keychain read failed. No variant and no message ever contains the
/// secret itself.
#[derive(Debug)]
pub enum KeychainError {
    /// No item with that service name exists in the keychain.
    NotFound,
    /// The read was refused or failed otherwise. The first read of an item can
    /// show an operating-system authorization prompt; a denied prompt lands
    /// here, as does an item that holds an empty secret.
    ReadFailed(String),
    /// This study implements the macOS path only.
    UnsupportedPlatform,
}

impl Display for KeychainError {
    fn fmt(&self, formatter: &mut Formatter) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(formatter, "no keychain item with that service name"),
            Self::ReadFailed(message) => write!(formatter, "keychain read failed: {message}"),
            Self::UnsupportedPlatform => {
                write!(formatter, "this study reads the macOS keychain only")
            }
        }
    }
}

impl std::error::Error for KeychainError {}

/// Read a generic-password item from the macOS keychain by service name.
///
/// The secret leaves the keychain only into this process's memory: `security`
/// is invoked with an argument array, its stdout is captured and never
/// printed. The first read of an item can show a macOS authorization prompt.
///
/// Detecting a missing item by matching `security`'s stderr is brittle across
/// system languages; production should call the Security framework directly
/// instead of parsing CLI output. The cross-platform map for production:
/// Windows Credential Manager (`CredRead`), Linux Secret Service
/// (`secret-tool lookup`).
pub fn read_macos(service: &str, account: Option<&str>) -> Result<String, KeychainError> {
    if service.trim().is_empty() {
        return Err(KeychainError::ReadFailed("the service name is empty".to_string()));
    }
    if !cfg!(target_os = "macos") {
        return Err(KeychainError::UnsupportedPlatform);
    }
    let mut command = Command::new("security");
    command.arg("find-generic-password").arg("-s").arg(service);
    if let Some(account) = account {
        command.arg("-a").arg(account);
    }
    // -w prints only the secret on stdout; it is captured here, never logged.
    let output = command
        .arg("-w")
        .output()
        .map_err(|error| KeychainError::ReadFailed(error.to_string()))?;
    if output.status.success() {
        let secret = String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        if secret.is_empty() {
            return Err(KeychainError::ReadFailed(
                "the keychain item holds an empty secret".to_string(),
            ));
        }
        return Ok(secret);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("could not be found") {
        Err(KeychainError::NotFound)
    } else {
        Err(KeychainError::ReadFailed(stderr.trim().to_string()))
    }
}

/// The Authorization header value for a key. Pure, so tests can check the
/// shape without a network or a keychain.
pub fn authorization_header(key: &str) -> String {
    format!("Bearer {key}")
}

/// Join a configured base address and a route the way the production provider
/// does: the address may carry a path prefix, trailing slashes are trimmed,
/// and routes are appended with their leading slash.
pub fn route(base_url: &str, path: &str) -> String {
    format!("{}{}", base_url.trim_end_matches('/'), path)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .max_redirects(0)
        // Error bodies carry the provider's own diagnosis (rejected key, plan,
        // quota); read them instead of collapsing every 4xx into a bare status.
        .http_status_as_error(false)
        .build()
        .into()
}

/// One GET, with a Bearer header when a key is given. Returns the status and
/// the parsed body; a 4xx/5xx is an answer, not a transport failure — the same
/// reading as the production probe. Transport errors are returned as strings;
/// they name the URL, never the key, which travels only in a header.
pub fn get(
    base_url: &str,
    path: &str,
    key: Option<&str>,
) -> Result<(u16, serde_json::Value), String> {
    let agent = agent();
    let request = agent.get(route(base_url, path));
    let request = match key {
        Some(key) => request.header("Authorization", authorization_header(key).as_str()),
        None => request,
    };
    match request.call() {
        Ok(mut response) => {
            let status = response.status().as_u16();
            let body = response
                .body_mut()
                .read_json::<serde_json::Value>()
                .unwrap_or(serde_json::Value::Null);
            Ok((status, body))
        }
        Err(error) => Err(error.to_string()),
    }
}

/// One JSON POST, with a Bearer header when a key is given. Same reading as
/// [`get`].
pub fn post_json(
    base_url: &str,
    path: &str,
    key: Option<&str>,
    body: &serde_json::Value,
) -> Result<(u16, serde_json::Value), String> {
    let agent = agent();
    let request = agent.post(route(base_url, path));
    let request = match key {
        Some(key) => request.header("Authorization", authorization_header(key).as_str()),
        None => request,
    };
    match request.send_json(body) {
        Ok(mut response) => {
            let status = response.status().as_u16();
            let body = response
                .body_mut()
                .read_json::<serde_json::Value>()
                .unwrap_or(serde_json::Value::Null);
            Ok((status, body))
        }
        Err(error) => Err(error.to_string()),
    }
}
