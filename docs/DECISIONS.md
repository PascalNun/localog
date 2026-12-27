# Decisions

This is the record of choices that shape LocaLog. It is not a backlog and it is not a list of every implementation detail.

Status words:

- **Accepted** — the direction is chosen.
- **Proposed** — a direction is being tested.
- **Open** — a decision is still needed.
- **Deferred** — deliberately postponed.
- **Superseded** — retained for history, but no longer current.

## Accepted decisions

### Product and workflow

1. LocaLog is a desktop-first, local-first application. The core workflow requires no account, cloud service, telemetry, or hosted AI provider.
2. The product hierarchy is `Project → Meeting → recordings, transcripts, protocols, exports`. There is no separate inbox as the centre of the product.
3. Imported audio and video are the first input. Microphone and system-audio recording remain a later phase and the Record action stays out of the first working shell.
4. The protocol is the outcome. Transcription is a reviewable source, not the final product.
   4a. **Nothing the application does to a person's material is destructive.** Every step keeps what it started from, and every change can be seen and undone. This is already how the product is built rather than something to work towards: imported originals are copied and never modified; a recording's trims and removals are a description of what to use, not a cut to the audio; the transcript working copy is separate from immutable revisions; protocol revisions are retained and a review belongs to one exact revision; speaker labels stay provisional until a person names them; corrections are shown in context before they apply and can be applied to some occurrences and not others; exports never silently overwrite; and a protocol with an unreadable stretch names it rather than closing over the hole.

   The consequence worth stating, because it decides interface questions: **it is what makes a confident default safe.** Offering to remember a corrected spelling for the whole project, ticked by default, would be reckless in a system where being wrong costs something; here undoing it is one click on the Names & terms screen. Where a mistake is cheap to reverse, the interface should do the useful thing without asking. Where it is not, it must ask — which is why sending, publishing, and deleting are different in kind and stay explicit.

5. Generated protocols remain drafts. Revisions are retained and a review belongs to one exact immutable revision.
6. Interface language and meeting/content language are separate settings.
7. Protocol styles are named professional presets with structured instructions and output expectations. They are not arbitrary prompt fields for each meeting. **A person can author their own**, which is how a firm makes the protocol the shape its own work needs; the constraint is that a style is a structured preset, not a free prompt box, and that it is reusable across meetings rather than retyped for each one. Only the shipped style exists today, and nothing in the application yet lets anybody create one.
8. The interface is a core product requirement equal to privacy and data reliability. It should feel calm, immediate, clear, and professional.
9. Barlow is the locally bundled primary application typeface. The reference images are directional, not a list of literal controls.

### Technology and data

10. The frontend uses Svelte with TypeScript.
11. Tauri is the desktop shell.
12. Rust owns application logic, storage, background work, and local runtime integration.
13. The first implementation is a small modular monolith. No universal workflow engine, public provider SDK, export crate, or large crate graph is needed yet.
14. SQLite is authoritative for identity, relationships, lifecycle state, revision metadata, job state, and artifact path/checksum records.
15. An immutable versioned artifact file is authoritative for the content of that committed revision. The file becomes visible only after durable writing and the corresponding database transaction.
16. Working autosave state is separate from immutable revisions. Imported originals are never silently modified.
17. Structured JSON is the canonical committed transcript representation. Any database projection is derived and rebuildable, not a second editable copy.
18. Markdown is the canonical protocol source. Markdown and plain text are the first exports.
19. IDs are opaque UUIDv7 values. Stored timestamps use UTC Unix milliseconds; meeting dates remain explicit professional dates.
20. Heavy work is supervised and kept off the interface thread. Progress, logs, process output, and retries are bounded. One heavy local task runs at a time until measurements show that a scheduler is needed.

### Local runtimes and models

21. FFmpeg/FFprobe are the first media boundary.
22. whisper.cpp is the first transcription runtime direction and should eventually be shipped as a signed sidecar.
23. sherpa-onnx is the accepted v0.1 direction for optional automatic speaker separation. Its executable is built as a target-specific Tauri sidecar and discovered automatically; its verified model files are prepared on first use with explicit consent. Labels remain provisional and editable.
24. Ollama is accepted for development spikes and early technical previews through a narrow loopback-only provider boundary. It remains an advanced fallback, not the normal setup path.
25. D-014’s original “discover installed models only” rule is superseded. Known transcription and diarisation models may be downloaded on demand with explicit user consent, HTTPS verification, checksums, atomic installation, and no silent acquisition. A model marketplace is not part of the product.
26. Reproducibility means recording provenance and resolved inputs, not promising byte-identical model output.

### Model setup guidance

- A fresh installation offers a short list of pinned, checksum-verified managed models with visible size, memory requirements and quality limits. Hardware suitability and measured protocol quality are separate claims. Known oversized models are unavailable on that machine; unknown memory is stated explicitly. The 0.8B candidate is for development tests, not a professional-quality recommendation.
- Settings persists the chosen runtime and model. An explicit Ollama choice wins over installed bundled files, and a missing explicit bundled choice is an error rather than a silent substitution. See [managed model details](MODEL_DOWNLOADS.md).

### Desktop window chrome

- macOS retains its native overlay controls. Linux uses an undecorated window with compact, translated app-owned window controls over the existing surfaces, plus native drag and resize operations. This avoids a separate title-bar band while remaining usable on floating desktops. Windows retains its native frame, and browser previews retain normal browser chrome.

### Scope and distribution

27. App-managed working storage is approved for v0.1, with documented locations and explicit exports. Backup/restore remains part of v0.1 hardening and a portable project bundle remains a later possibility.
28. macOS 13+ on Apple Silicon is the provisional first platform. An M1 Mac with 8 GB RAM is the weakest representative test machine. Windows and Linux remain intended platforms.
29. LocaLog is licensed under GPL-3.0-or-later. Third-party runtimes, models, fonts, binaries, and assets retain their own licences and need separate distribution review.
30. The repository is public as `PascalNun/localog`. Issues and project management should follow real implementation needs rather than reproduce a speculative backlog.
31. Protocol model choice is a global preference in Settings. The normal workflow reuses that choice; optional language-specific profiles and per-meeting overrides remain advanced possibilities. Downloading another model never changes that choice. Every job records the exact resolved model checksum, runtime, and settings used.
32. Speaker profiles are a separate, consent-gated layer above anonymous diarisation labels. A confirmed display name may be remembered for a project, but voice-derived signatures are sensitive biometric-like data: they must be opt-in, local-only, separately deletable, never silently matched into a transcript, and never treated as a confirmed identity without review.

## Proposed architecture direction

The bundled llama.cpp runtime is the current self-contained path for protocol generation, pending clean-machine validation. It starts only for a protocol job and stops afterwards; its models are explicitly downloaded, checksum-verified, and selected in Settings.

## Open questions

These are the questions that still affect product behaviour, distribution, or long-term architecture.

1. Does the bundled llama.cpp path pass clean-machine, memory, cancellation, and licensing validation well enough to become the public protocol-generation runtime?
2. What is the minimum backup/restore experience for v0.1 hardening, and when should a portable project bundle become an acceptance criterion?
3. Which interface locales ship first? Meeting language is now chosen independently through project defaults and per-meeting overrides; the first interface locale is still English.
4. Should speaker separation be on by default when its runtime is available, or remain an explicit optional step?
5. Should language detection be offered as an advisory preflight, and what confidence threshold would make it useful without overriding the selected language?
6. Will macOS distribution use a direct notarised build, the Mac App Store, or both? The answer affects sandboxing and sidecars.
7. Which transcript content should remain canonical if a future structured transcript view and Markdown editing surface both exist? The current answer is one structured JSON transcript artifact, with derived views rather than two editable sources.
8. What exact encrypted-at-rest mechanism should protect opt-in voice signatures, and should profiles remain project-scoped in v0.1 or support an explicitly enabled global scope?

## Deferred decisions

- integrated recording;
- collaboration, sharing, accounts, cloud sync, calendars, live bots, and mobile applications;
- semantic search across projects;
- speaker voice matching and reusable voice signatures until the consent, encryption, deletion, and review flow is specified;
- DOCX/PDF export and a rich template designer;
- a public provider/plugin SDK and broad capability negotiation;
- a portable project-bundle format beyond basic backup/restore;
- organisation-controlled remote processing.

## How decisions are made

A decision belongs here when it changes the product promise, data safety, user workflow, distribution model, or a boundary that future work will depend on. A spike can provide evidence, but evidence is not automatically a decision.

When a decision changes, update the accepted summary and the affected product or architecture document in the same change. Keep the old reasoning only when it helps explain why the decision changed.

## Evidence that shaped the current direction

- The storage study established the file-before-database visibility rule, separate working state, checksum reconciliation, and recovery behaviour.
- The process study established argument-array invocation, bounded output, process-group cancellation, and a single heavy-work lane.
- The media study established the normalised mono/16 kHz boundary, provenance requirements, and why Python/PyTorch Whisper is not the public distribution baseline.
- The local provider study established the narrow loopback Ollama boundary, exact installed-model checks, cancellation, bounded responses, and provenance.
- The Markdown study established separate autosave and immutable revisions, sequenced saves, and deterministic plain-text export.
- The speaker study made sherpa-onnx viable as a candidate, while also showing that synthetic accuracy is not enough to accept real meeting quality.
- The model evaluation showed that vocabulary helps proper nouns, long context is expensive, and protocol quality—not model size alone—is the critical question.

The detailed measurements remain in the research and spike documents. They should be read as evidence for the decisions above, not as additional requirements.

## 24 October 2026 — Trial Linux Flatpak packaging

Add an opt-in binary-based Flatpak build from the same sidecar-bearing Debian
artifact. Keep Debian/AppImage as the existing outputs; the Flatpak is experimental
until portal import/export, model loading, playback, recording and updates pass
on real desktops. No Flathub publication or automatic update channel is implied.
The package uses a separate Flatpak workspace and explicit user backup/restore
rather than silently migrating the development workspace. See packaging/flatpak.

## 24 October 2026 — Direct PDF saving on Linux

Keep the existing HTML print sheet and pagination as the PDF renderer. Use
WebKitGTK’s print-to-file operation with explicit PDF settings, a private temporary
file and the shared no-overwrite publication boundary. Linux Export PDF opens a
save chooser, not a print panel. The macOS/Windows print path remains unchanged
until a direct native implementation is validated. Errors must be visible; a
screen-reader announcement alone is insufficient export feedback.

## 07 November 2026 — Optional custom generation endpoint

The protocol provider can be pointed at an explicit Ollama-compatible endpoint
(`generation.endpoint` in Settings, behind the existing advanced disclosure),
defaulting to loopback exactly as before. Decision 24's loopback-only boundary
remains the default and the product promise: nothing is sent anywhere unless
somebody deliberately sets an address.

Setting a non-empty address requires a ticked acknowledgement, written in the
interface's own language, that recordings and transcripts will be sent to that
server. The address is validated (http/https only, a host, no embedded
credentials — those would sit in plaintext settings, so bearer-token auth is
deliberately left for a keychain-backed design), and it is recorded with every
generation job, so an existing protocol always names the server it came from.
Provider status shows the active endpoint and marks it as remote.

The API flavor is detected by probing the address when it is saved, never chosen
by the person: Ollama answers `/api/version`, OpenAI-compatible servers (LM
Studio, llama-server, vLLM) list `/v1/models`, Anthropic-compatible servers
answer `/v1/messages`. Any local LM box therefore works without configuration
beyond its address. The test harnesses additionally read
`LOCALOG_PROVIDER_ENDPOINT` (and optionally `LOCALOG_PROVIDER_FORMAT`) from the
environment, which never reaches a stored setting.

## 12 December 2026 — The model is a default plus a choice, not the product

Protocol quality has been the active work front since August, and it has
answered what it was asked: the harnesses measure adherence, coverage and spend
repeatably; the ladder carries measured models with an honest recommendation;
and the structural checks — the fidelity rules, the action-table repair, the
reasoning diagnosis — repair the bad draws they can see without a person's
help. The ceiling that remains is the model's, and a model is a choice.
**LocaLog ships a measured default and lets a person choose another.** A model
enters the ladder when one is proposed and the harnesses have run on it, not
because the quality front is open.

What takes the quality front's place is everything the model sits inside:

- **Speaker separation that works correctly and is easy to use.** The machinery
  is fast and cheap; what is missing is an embedding model that matches the
  first audience's languages (the shipped one is trained on Chinese), an
  automatic speaker count that is either trusted or corrected in one click, and
  names that reach the protocol rather than labels that stop at the transcript.
- **Sidecars that work everywhere without help.** Six of the seven build from
  pinned sources; the seventh, Windows FFmpeg, is a checksum against a rolling
  third-party release that prunes itself monthly — the pin broke the first
  Windows build after four months. The fix is to hold the reviewed binary
  somewhere stable, not to chase the rolling release.
- **Out of the box, on a machine that is not the development one.** An
  installer and the whole path with no terminal, no Ollama and no pre-installed
  models. Nothing has been validated that way yet: the Windows build has never
  been run by a person. Linux has been checked on one distribution (Omarchy),
  including in-app recording from the microphone and from system audio with the
  result transcribed; a real recorded meeting has not been run through there.

Protocol quality is still the acceptance question for whichever model ships as
the default — the checks and the harnesses stay — but it is no longer the thing
to work on next.

## 27 December 2026 — Keychain-backed API keys for custom endpoints

API keys for custom generation endpoints are stored in the operating
system's credential store — macOS Keychain, Windows Credential Manager,
Linux Secret Service — in an item LocaLog creates and reads itself. The
key is injected as a Bearer header at request time, including during
flavor detection, and is never written to settings, artifacts, logs or
job provenance; provenance records the endpoint, never the key.
Endpoints without authentication keep working unchanged, and the existing
acknowledgement still gates sending meeting content to a remote address.

The design and its open details are in [KEYCHAIN_AUTH.md](KEYCHAIN_AUTH.md);
the evidence is the [keychain-auth spike](../spikes/keychain-auth/README.md),
whose live run against a real hosted endpoint succeeded end to end.
Implementation is planned; the macOS path is the one validated so far, and
the Windows and Linux paths remain unverified until tested on those systems.
