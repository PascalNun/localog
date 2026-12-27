# Keychain-backed bearer-token study

This isolated crate studied how the custom generation endpoint could authenticate to a hosted provider: the API key lives in the operating system's credential store, is read at request time and travels as a Bearer header — never in settings, never in a URL, never in an artifact. It is evidence for the deferred keychain-backed design noted in `src-tauri/src/provider.rs` (`normalize_endpoint`) and `docs/DECISIONS.md`. The study makes no decision and is not production architecture.

## What it covered

- Reading a generic-password item from the macOS keychain by service name, through an argument-array invocation of `security`; the secret is captured into process memory and never printed. The first read of an item can show a macOS authorization prompt.
- Bearer-header injection on OpenAI-compatible routes, joining addresses the way the production provider does: the configured address may carry a path prefix, and routes are appended to it.
- What a hosted OpenAI-compatible endpoint answers without a key — the failure mode the production probe hits today, because it runs unauthenticated — and with one.
- One minimal chat completion against a real tenant, the call that spends credits.

## Results

Portable checks (`cargo test`): 6 passed — route joining with a path prefix, trailing-slash handling, header shape, empty-service refusal before any keychain access, secret-free error messages, and a transport error that never contains the key.

Live run against a real hosted OpenAI-compatible endpoint (a European business-AI provider serving its plain OpenAI-compatible API under a path prefix; tenant domain redacted):

- Unauthenticated `GET /v1/models` → `401` with the provider's own error body. This confirms the current failure mode: the production flavor probe runs without credentials, so saving such an endpoint fails at detection today.
- Authenticated run (keychain read, model list, one minimal completion): pending — the keychain item the run reads had not been created yet at the time of writing.

## Production considerations, not covered by this study

- Cross-platform map: Windows Credential Manager (`CredRead`), Linux Secret Service (`secret-tool lookup`). This study implements the macOS path only, the main validation platform.
- Writing and deleting items. A secret passed as a command-line argument is visible in the process list; production should use the Security framework or stdin rather than `security add-generic-password -w <secret>`.
- Detecting a missing item by matching `security`'s stderr is brittle across system languages; production should call the Security framework directly.
- A service/account naming convention, and interface wording for the states a hosted endpoint adds: key missing, key rejected (401), plan or admin refuses API access (403), credits exhausted or rate limited (429). The production error taxonomy has no categories for these yet.
- Error bodies: this study reads 4xx bodies (`http_status_as_error(false)`) because they carry the provider's own diagnosis; the production probe currently collapses them into a bare status.

## Running

Portable checks, no network or keychain needed:

```sh
cargo test
```

Live run — reads a real key, contacts a real tenant, spends one small completion:

```sh
LOCALOG_SPIKE_ENDPOINT=https://<host>/<path-prefix> \
  cargo test --test live_hosted -- --ignored --nocapture --test-threads=1
```

The address stops before `/v1`; routes are appended as the production provider joins them, so a provider serving its API under a path prefix is configured up to that prefix. Optional environment: `LOCALOG_SPIKE_KEYCHAIN_SERVICE` (default `localog-amber`), `LOCALOG_SPIKE_MODEL` (default: the first model the tenant lists). The key is never printed.
