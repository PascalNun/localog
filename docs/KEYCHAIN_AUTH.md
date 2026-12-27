# Keychain-backed API keys for custom endpoints

Status: **Accepted** — decision recorded in DECISIONS.md, 27 December 2026.
Implementation: **Planned**. The macOS path is validated by the spike's live
run; the Windows and Linux paths are **Unverified** until tested on those
systems.
Evidence: [spikes/keychain-auth](../spikes/keychain-auth/README.md), including a live run against a real hosted endpoint on 27 December 2026.

## The problem

The custom generation endpoint accepts any address but sends no credentials. Hosted OpenAI-compatible providers require a Bearer API key on every call, so today such an endpoint fails at flavor detection: the probe runs unauthenticated and the provider answers 401. Bearer-token auth is deliberately deferred in `src-tauri/src/provider.rs` (`normalize_endpoint`) pending a keychain-backed design. People need to store an API key safely on macOS, Windows and Linux.

## Design

1. **Store.** The operating system's credential store, reached through the Rust `keyring` crate: macOS Keychain, Windows Credential Manager, Linux Secret Service. The dependency is justified — hand-rolling three OS APIs would be fragile, and this is a hard problem, not a small one. LocaLog creates and reads its **own** generic item (service `localog`, account derived from the endpoint host), never an item a person saved in another app. Evidence for this choice: on macOS 27 the Passwords app writes to a store the command-line tools cannot search and Keychain Access no longer ships, so depending on user-created items would be fragile.
2. **Secret handling.** The key is entered in the settings disclosure, stored only in the OS store, read at request time and injected as `Authorization: Bearer …`. It is never written to settings, SQLite, artifacts, logs, or the endpoint URL (`normalize_endpoint` already refuses embedded credentials). Job provenance records the endpoint, never the key.
3. **Consent.** Unchanged: the existing translated acknowledgement that meeting content will be sent to the address still gates saving. The key field sits behind it. Provider status marks the endpoint as remote, as today.
4. **Detection authenticates too.** When a key is stored, the flavor probe sends it; otherwise hosted endpoints keep failing detection. Endpoints without auth — Ollama, LM Studio, local servers — keep working unchanged, and the key field stays optional.
5. **Error states.** New translated, actionable messages: key missing for an endpoint that needs one; key rejected (401); plan or admin refuses API access (403); credits exhausted or rate limited (429). Remote model lists appear in the model picker.
6. **Platform notes and verification.** macOS path implemented and tested on the main validation platform. Windows and Linux paths are **Unverified** until tested on those systems; the feature is not Done before that. Linux without a running secret service needs an honest error or a documented fallback. First read by the app can show an OS authorization prompt on macOS; the interface should say so.
7. **Lifecycle.** Clearing the endpoint or the key deletes the OS item. Backup and restore never carry keys; they stay in the OS store.

## Proposed decision text (for DECISIONS.md, on approval)

> API keys for custom generation endpoints are stored in the operating system's credential store — macOS Keychain, Windows Credential Manager, Linux Secret Service — in an item LocaLog creates and reads itself. The key is injected as a Bearer header at request time, including during flavor detection, and is never written to settings, artifacts, logs or job provenance. Endpoints without authentication keep working unchanged.

## Open details

- Whether the model picker shows per-model credit pricing when the provider reports it.
- One key per endpoint (proposal: account = endpoint host) or one global key.
- The Linux fallback when no secret service is running.
- Interface wording for the key field and for the macOS authorization prompt.
