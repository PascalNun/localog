# Using LocaLog

This guide is for using LocaLog: setting it up, running a meeting through it,
and knowing what happens to your data. For what LocaLog is for, read the
[README](../README.md); for how it is built, the [documentation index](README.md)
lists the deeper documents.

LocaLog is an early alpha (0.0.3). I use the macOS build every day. The Linux
and Windows builds exist, but they have had little testing outside CI. The
[release notes](releases/v0.0.3-alpha.md) list what is still untested — read
them before you rely on the output.

## First setup

Before the first meeting, two models need to be on this device: one for
transcription, one for writing protocols. Both download once and stay. The
button shows the size before anything is fetched, and where a licence
requires it, the terms appear first.

### Transcription — Settings → Transcription

![Transcription settings](../website/screenshots/13-settings-transcription.png)

Three presets: **Fast**, **Balanced**, **Accurate**. They trade speed and
memory against accuracy; Balanced is the everyday choice. The model downloads
the first time you transcribe, or when you press its download button, and
stays until you remove it on the same page.

### The protocol model — Settings → Models

![Model settings](../website/screenshots/12-settings-models.png)

Settings → Models shows how much memory this computer has and recommends a
size class. Each card says what the model is, who makes it, its download size,
and whether it is installed; installed models can be removed from their card.

The app ships its own protocol runtime, so nothing else needs installing. The
same page also offers:

- **Use your own Ollama instead** — models from an Ollama you already run.
- **From disk** — a model file you already have (LM Studio, Atomic Chat,
  Ollama, …) is used where it lies: no download, no copy. Removing it only
  takes it out of the list; the file stays on disk.
- **Use a different server** — see [Using your own server](#using-your-own-server).
- Or download one of the listed models, which is the default path.

A model that fits your memory can still write a weak protocol, so read the
first draft before you share it.

## The workflow

```text
Project → Meeting → Import or record → Review recording → Transcribe
        → Review transcript → Generate → Edit → Export
```

**Projects and meetings.** A project groups the meetings of one effort and
holds their defaults: language, protocol style, and the project's names and
terms. A meeting belongs to a project and keeps its recording, transcript,
and protocols together.

![Projects](../website/screenshots/02-projects.png)

**Importing or recording.** A meeting takes its audio either as an imported
file (audio or video) or recorded live in the app. Live recording captures the
microphone and, with the operating system's permission granted, the system
audio. On macOS that is the _Screen & System Audio Recording_ permission;
without it, a call records as silence rather than as an error. Windows uses
WASAPI loopback, Linux the sound server's monitor source. The Linux recorder
has been checked with synthetic sources; a real recorded meeting on Linux is
still unvalidated. An imported file is copied into the workspace and never
modified.

![New meeting](../website/screenshots/04-new-meeting.png)

**Reviewing the recording.** Before transcribing, you can trim the start and
end and mark passages in the middle for removal — the small talk before the
meeting, the broken stretch of a call. The waveform shows where speech
actually is. The edits are a description, not a cut: the recording stays
whole, they apply only when the working audio for transcription is built, and
you can change them until then.

![Recording review](../website/screenshots/06-recording-review.png)

**Transcribing and reviewing.** Transcription runs on this device and takes
about as long as the meeting on an average machine. You get a transcript with
speaker labels and a player that jumps to any passage. Passages the model was
unsure about are marked and listed under _Show unclear passages_. Every
segment is editable; rename a speaker once and it stays renamed. The project's
[names and terms](#names--terms) tell the transcriber how to spell what it
cannot guess.

![Transcript review](../website/screenshots/07-transcript.png)

**Generating and editing.** Pick a style and the model writes a draft —
seconds to a couple of minutes, depending on the model and the meeting. The
draft opens in an editor beside the transcript, so you can check a claim
against what was actually said. Generating again creates a new revision;
older ones stay restorable in the History tab. _Mark reviewed_ freezes the
revision you are happy with. Export offers PDF, Word (DOCX), Markdown, and
plain text; the default is set in Settings → General.

![Protocol editor](../website/screenshots/08-protocol-formal.png)

**Protocol styles.** Three ship with the app: _Formal minutes_ (discussion,
decisions, actions), _Internal working note_ (summary, discussion, next
steps), and _Technical decision log_ (alternatives, constraints, explicit
decisions). Styles are text, not code — the Protocol styles page edits them
directly, and a project can default to a different one. A style decides what
the document contains, not how it looks.

![Protocol styles](../website/screenshots/09-styles.png)

## Speaker differentiation

Off until you enable it in Settings → Transcription. When on, the transcript
labels who spoke, turn by turn. Two model files download once; the recording
never leaves the device. The labels are provisional — rename them when you
know who is speaking. It never blocks a transcript: without it, transcription
continues with generic, editable labels.

## Names & terms

![Names and terms](../website/screenshots/10-vocabulary.png)

A project's list of the names, firms, places, and abbreviations its meetings
use, so the transcriber spells them correctly. Ordinary terminology usually
comes out right without being listed; the names are worth adding. The list
belongs to the project and applies to all its meetings — enter each name
once, and edit or remove it any time (Library → Names & terms).

## Using your own server

By default, everything runs on this device. Settings → Models → _Use a
different server_ points protocol generation at a server you name: Ollama,
OpenAI-compatible, or Anthropic-compatible — for example another computer on
your network with more memory.

Before anything is sent, the app tells you what changes:

- Recordings and transcripts go to that address. Use `https://` for a server
  outside your own network.
- Nothing is sent anywhere unless you set a server.
- Connecting needs an explicit tick: _I understand that meeting content will
  be sent to this address._

The entry takes an address, the model on that server, and an optional API
key. The key goes into the operating system's keychain, never into LocaLog's
files; leave the field empty to keep a saved key. Saved connections are listed
on the same page — switch between them or remove them; the active one is
marked _In use_. How keys are stored is written down in
[KEYCHAIN_AUTH.md](KEYCHAIN_AUTH.md).

## Storage, space, and backup

![Storage settings](../website/screenshots/14-settings-storage.png)

The workspace is an ordinary folder — on macOS
`~/Library/Application Support/app.localog.desktop`, elsewhere the usual
per-user application-data folder. Settings → Storage shows the exact path and
opens it in your file manager. It holds projects, meetings, recordings,
transcripts, protocols, and downloaded models.

_Free up space_ removes only the prepared audio — the mono working copies
transcription is built from. The app rebuilds them when needed; recordings,
transcripts, and protocols are untouched. _Back up now_ writes the workspace
as an ordinary folder you can put on a drive. Downloaded models and prepared
audio are left out on purpose: both are rebuilt when needed.

## Settings at a glance

- **General** — interface language, default export format.
- **Models** — the protocol model: downloads, from-disk files, own Ollama, own
  server.
- **Transcription** — quality preset, speaker differentiation, runtime details.
- **Storage** — workspace path, space used, free up space, backup.
- **Appearance** — theme: automatic, light, or dark.

## What is local and what is not

With no server configured, audio, transcripts, and protocols never leave the
device. There is no account, no telemetry, no hosted service, and exports are
written only where you choose. The one exception is a server you configure
yourself, gated behind the acknowledgement above.

## Where to read more

- [README](../README.md) — what LocaLog is for and the current state.
- [Documentation index](README.md) — every project document and its audience.
- [MODEL_DOWNLOADS.md](MODEL_DOWNLOADS.md) — pinned model sources, memory
  guards, and validation limits.
- [KEYCHAIN_AUTH.md](KEYCHAIN_AUTH.md) — how server API keys are stored.
- [ARCHITECTURE.md](ARCHITECTURE.md) — how storage and local work are built.
- [LINUX_DEVELOPMENT.md](LINUX_DEVELOPMENT.md) — Linux setup and its limits.
- [PLAN.md](PLAN.md) — what is implemented, partial, and unverified right now.
