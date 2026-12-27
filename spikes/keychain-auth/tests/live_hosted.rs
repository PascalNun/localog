//! Live run against a real hosted OpenAI-compatible endpoint. Ignored by
//! default: it reads a real key from the keychain, contacts a real tenant and
//! spends one small chat completion of the tenant's credits.
//!
//! Run with:
//!
//! ```sh
//! LOCALOG_SPIKE_ENDPOINT=https://<customerDomain>.example.example/api/beta/openai \
//!   cargo test --test live_hosted -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The address stops before `/v1`: routes are appended the way the production
//! provider joins them. Optional environment:
//! - `LOCALOG_SPIKE_KEYCHAIN_SERVICE` — keychain service name (default
//!   `localog-amber`);
//! - `LOCALOG_SPIKE_MODEL` — model id (default: the first model the tenant
//!   lists).
//!
//! The key is never printed. The first keychain read can show a macOS
//! authorization prompt.

use localog_keychain_auth_spike::{KeychainError, get, post_json, read_macos};
use serde_json::json;

fn excerpt(value: &serde_json::Value) -> String {
    let text = value.to_string();
    text.chars().take(300).collect()
}

#[test]
#[ignore = "reads a real key, contacts a real tenant, spends credits"]
fn live_hosted() {
    let endpoint = std::env::var("LOCALOG_SPIKE_ENDPOINT").unwrap_or_else(|_| {
        panic!("set LOCALOG_SPIKE_ENDPOINT to the provider base address, without /v1")
    });
    let service =
        std::env::var("LOCALOG_SPIKE_KEYCHAIN_SERVICE").unwrap_or_else(|_| "localog-amber".into());

    // 1. What the endpoint answers without a key — the failure mode the
    //    production probe hits today, since it runs unauthenticated.
    match get(&endpoint, "/v1/models", None) {
        Ok((status, body)) => {
            println!("unauthenticated GET /v1/models -> {status} {}", excerpt(&body));
        }
        Err(error) => println!("unauthenticated GET /v1/models -> transport error: {error}"),
    }

    // 2. Read the key from the keychain. Never printed.
    let key = match read_macos(&service, None) {
        Ok(key) => {
            println!(
                "key read from keychain service '{service}' ({} characters)",
                key.chars().count()
            );
            key
        }
        Err(KeychainError::NotFound) => panic!(
            "no keychain item named '{service}'; create one in Keychain Access \
             (File > New Password Item, service name '{service}', the API key as password)"
        ),
        Err(error) => panic!("keychain read failed: {error}"),
    };

    // 3. The model list with the key.
    let (status, body) = get(&endpoint, "/v1/models", Some(&key))
        .unwrap_or_else(|error| panic!("authenticated GET /v1/models failed: {error}"));
    println!("authenticated GET /v1/models -> {status} {}", excerpt(&body));
    let models: Vec<String> = match status {
        200 => body
            .get("data")
            .and_then(serde_json::Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry.get("id")?.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        401 => panic!("the key was rejected (401)"),
        403 => panic!("the tenant refuses API access (403): plan or admin setting"),
        other => panic!("unexpected status {other}: {}", excerpt(&body)),
    };
    println!("tenant lists {} models: {:?}", models.len(), models);
    assert!(!models.is_empty(), "the tenant lists no models");

    // 4. One minimal chat completion — the generation shape end to end. This
    //    is the call that spends credits.
    let model =
        std::env::var("LOCALOG_SPIKE_MODEL").unwrap_or_else(|_| models[0].clone());
    let request = json!({
        "model": model,
        "messages": [{"role": "user", "content": "Answer with exactly: OK"}],
        "max_tokens": 8,
        "stream": false
    });
    let (status, body) = post_json(&endpoint, "/v1/chat/completions", Some(&key), &request)
        .unwrap_or_else(|error| panic!("POST /v1/chat/completions failed: {error}"));
    println!("POST /v1/chat/completions -> {status} {}", excerpt(&body));
    match status {
        200 => {
            let answer = body
                .get("choices")
                .and_then(serde_json::Value::as_array)
                .and_then(|choices| choices.first())
                .and_then(|choice| choice.get("message"))
                .and_then(|message| message.get("content"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            println!("answer (truncated): {}", answer.chars().take(200).collect::<String>());
            if let Some(usage) = body.get("usage") {
                println!("usage: {}", excerpt(usage));
            }
        }
        401 => panic!("the key was rejected (401)"),
        403 => panic!("the tenant refuses API access (403): plan or admin setting"),
        429 => panic!("credits exhausted or rate limited (429): {}", excerpt(&body)),
        other => panic!("unexpected status {other}: {}", excerpt(&body)),
    }
}
