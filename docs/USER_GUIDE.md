# Using LocaLog

This guide is for someone using the application: setting it up, running a
meeting through it, and knowing what happens to their data. It names the
interface as it is written on screen. For the problem LocaLog solves and the
project behind it, start with the [README](../README.md); for the technical
shape, the [documentation index](README.md) lists every deeper document.

LocaLog is an early alpha (0.0.3). The macOS build is the one in daily use;
Linux and Windows builds exist but have had little testing outside CI. The
[release notes](releases/v0.0.3-alpha.md) say what is untested before you rely
on the output.

## First setup

Two things need a model before the first meeting: transcription and protocol
writing. Both download once and then stay on this device. Nothing is fetched
silently — the size is shown on the button, and where a licence requires it,
the terms are shown before anything is downloaded.

### Transcription — Settings → Transcription

Three quality presets: **Fast**, **Balanced**, **Accurate**. They trade speed
and memory against accuracy; Balanced is the everyday choice. The preset's
model downloads the first time transcription runs (or when you press the
download button on the page) and is kept for good. The chosen model can be
removed again from the same page.

### The protocol model — Settings → Models

The model that writes protocol drafts. The page reports how much memory this
computer has and recommends a size class; each card says what the model is,
who makes it, its download size, and whether it is installed. Installed models
can be removed from their card.

The app ships its own protocol runtime, so no separate installation is
needed. Four alternatives exist, all on the same page:

- **Use your own Ollama instead** — if you already run Ollama, its installed
  models can be used directly.
- **From disk** — a model file you already have (from LM Studio, Atomic Chat,
  Ollama or anywhere else) is used where it lies: no download, no copy.
  Removing it only takes it out of the list; the file stays on disk.
- **Use a different server** — see [Using your own server](#using-your-own-server).
- Downloading one of the listed models, which is the default path.

One honest caveat, also stated in the app: a model that fits your memory can
still write a weak protocol. The first draft deserves review.

## The workflow

```text
Project → Meeting → Import or record → Review recording → Transcribe
        → Review transcript → Generate → Edit → Export
```

**Projects and meetings.** A project groups the meetings of one effort and
holds their defaults: language, protocol style, and the project's names and
terms. A meeting belongs to a project and carries its recording, transcript,
and protocols together.

**Importing or recording.** A meeting takes its audio either as an imported
file (audio or video) or recorded live inside the app. Live recording captures
the microphone and, with the operating system's permission granted, the system
audio — on macOS that is the _Screen & System Audio Recording_ permission, and
without it a call records as silence rather than as an error. On Windows the
recorder uses WASAPI loopback; on Linux the desktop sound server's monitor
source. The Linux recorder has been checked with synthetic sources; a real
recorded meeting on Linux is still unvalidated. The imported file is copied
into the workspace and never modified.

**Reviewing the recording.** Before transcribing, the start and end can be
trimmed and passages in the middle marked for removal — the small talk before
the meeting, the broken stretch of a call. The waveform shows where speech
actually is. These edits are a description, not a cut: the recording stays
whole, the edits apply only when the working audio for transcription is built,
and they can be changed until then.

**Transcribing and reviewing the transcript.** Transcription runs locally and
takes roughly the length of the meeting on an average machine. The result is a
transcript with speaker labels and a player that jumps to any passage.
Passages the model was unsure about are marked and listed under _Show unclear
passages_. Every segment is editable, speakers can be renamed once and stay
renamed, and the project's [names and terms](#names--terms) tell the
transcriber how to spell what it cannot guess.

**Generating and editing the protocol.** With the transcript settled, a
protocol style is chosen and the model writes a draft — seconds to a couple of
minutes depending on model and meeting length. The draft opens in an editor
beside the transcript, so a claim can be checked against what was actually
said. Generating again creates a new revision; earlier revisions stay
restorable from the History tab. When the draft is yours, _Mark reviewed_
freezes that exact revision as the reviewed one. Export offers PDF, Word
(DOCX), Markdown, and plain text; the default format is a setting
(Settings → General).

**Protocol styles.** Three ship with the app: _Formal minutes_ (discussion,
decisions, actions), _Internal working note_ (summary, discussion, next
steps), and _Technical decision log_ (alternatives, constraints, explicit
decisions). Styles are text, not code — the Protocol styles page edits them
directly, and a project can default to a different one. A style says what the
document contains, not how it looks.

## Speaker differentiation

Optional, and off until enabled in Settings → Transcription. When on, the
transcript labels who spoke, turn by turn. It needs two verified local model
files, which download once; the recording stays on this device throughout.

The labels are provisional — rename them only when you know the participant.
Speaker differentiation never blocks a transcript: if its runtime is
unavailable, transcription continues with generic, editable speaker labels.

## Names & terms

A project's list of the names, firms, places, and abbreviations its meetings
use, so the transcriber spells them correctly. Ordinary professional
terminology is usually transcribed correctly without being listed; the names
are the ones worth adding. The list belongs to the project and applies to all
of its meetings — each name is entered once, and can be edited or removed at
any time (Library → Names & terms).

## Using your own server

By default everything runs on this device. Settings → Models → _Use a
different server_ points protocol generation at a server you name instead.
Supported APIs: **Ollama**, **OpenAI-compatible**, and
**Anthropic-compatible** — for example another computer on your own network
with more memory.

What this changes, stated plainly in the app before anything is sent:

- Recordings and transcripts are sent to that address. Use `https://` for a
  server outside your own network.
- Nothing is sent anywhere unless you set a server. With no server configured,
  the core workflow never leaves the device.
- Connecting requires an explicit acknowledgement: _I understand that meeting
  content will be sent to this address._

The server entry takes an address, the model on that server, and an optional
API key. The key is stored in the operating system's keychain, never in
LocaLog's files; leaving the field empty keeps a saved key. Saved connections
are listed on the same page and can be switched between or removed; the active
one is marked _In use_. The technical design of key storage is in
[KEYCHAIN_AUTH.md](KEYCHAIN_AUTH.md).

## Storage, space, and backup

The workspace is an ordinary folder — on macOS
`~/Library/Application Support/app.localog.desktop`, elsewhere the usual
per-user application-data location; Settings → Storage shows the exact path
and opens it in your file manager. It holds projects, meetings, recordings,
transcripts, protocols, and downloaded models.

_Free up space_ removes only the prepared audio — the mono working copies
transcription is built from — which the app rebuilds whenever needed.
Recordings, transcripts, and protocols are untouched. _Back up now_ writes the
whole workspace as an ordinary folder you can put on a drive; two things are
left out on purpose because they are rebuilt when needed: downloaded models
and prepared audio.

## Settings at a glance

- **General** — interface language, default export format.
- **Models** — the protocol model: downloads, from-disk files, own Ollama, own
  server.
- **Transcription** — quality preset, speaker differentiation, runtime details.
- **Storage** — workspace path, space used, free up space, backup.
- **Appearance** — theme: automatic, light, or dark.

## What is local and what is not

With no server configured: audio, transcripts, and protocols never leave the
device; there is no account, telemetry, or hosted service. Exports are written
only to the location you choose. The one deliberate exception is a configured
server, described above — and it is gated behind an explicit acknowledgement
every time it is set up.

## Where to read more

- [README](../README.md) — what LocaLog is for and the current state.
- [Documentation index](README.md) — every project document and its audience.
- [MODEL_DOWNLOADS.md](MODEL_DOWNLOADS.md) — pinned model sources, memory
  guards, and validation limits.
- [KEYCHAIN_AUTH.md](KEYCHAIN_AUTH.md) — how server API keys are stored.
- [ARCHITECTURE.md](ARCHITECTURE.md) — how storage and local work are built.
- [LINUX_DEVELOPMENT.md](LINUX_DEVELOPMENT.md) — Linux setup and its limits.
- [PLAN.md](PLAN.md) — what is implemented, partial, and unverified right now.
