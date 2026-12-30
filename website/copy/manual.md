# Manual page copy

Audience: someone who has read the introduction and workflow pages and now
wants the reference: how to set the app up, and how the optional parts work.
The workflow itself lives in `workflow.md`, the settings tour in
`settings.md` — this page covers what those two do not: first setup, speaker
differentiation, own servers, names & terms, storage.

---

## First setup — `screenshots/13-settings-transcription.png`, `screenshots/12-settings-models.png`

Two models need to be in place before the first meeting, and both download
once and then stay on this device. The size is shown on the button before
anything is fetched.

**Transcription** (Settings → Transcription): three quality presets — Fast,
Balanced, Accurate — trading speed and memory against accuracy. Balanced is
the everyday choice. The model downloads the first time transcription runs.

**The protocol model** (Settings → Models): the page reports this computer's
memory and recommends a size class. Each card says what the model is, who
makes it, and what it costs. The app ships its own protocol runtime, so
nothing else needs installing. Alternatives on the same page: your own
Ollama, a model file you already have on disk, or a server you name (below).

One caveat, stated in the app too: a model that fits your memory can still
write a weak protocol. The first draft deserves review.

## Speaker differentiation — `screenshots/13-settings-transcription.png`

Optional, off until enabled in Settings → Transcription. When on, the
transcript labels who spoke, turn by turn. Two model files download once; the
recording never leaves the device. The labels are provisional — rename them
when you know the participant. It never blocks a transcript: without it,
transcription continues with generic, editable labels.

## Your own server — `screenshots/12-settings-models.png`

By default everything runs on this device. Settings → Models → _Use a
different server_ points protocol generation at a server you name: Ollama,
OpenAI-compatible, or Anthropic-compatible — for example another computer on
your own network with more memory.

What changes, stated plainly before anything is sent: recordings and
transcripts go to that address (use `https://` outside your own network),
connecting requires ticking _I understand that meeting content will be sent
to this address_, and an optional API key is stored in the operating system's
keychain, never in LocaLog's files. Nothing is sent anywhere unless a server
is set. Saved connections can be switched between or removed; the active one
is marked _In use_.

## Names & terms — `screenshots/10-vocabulary.png`

A project's list of the names, firms, places, and abbreviations its meetings
use, so the transcriber spells them correctly. Ordinary terminology is usually
transcribed right without being listed; the names are the ones worth adding.
The list belongs to the project and applies to all of its meetings — each
name is entered once.

## Storage and backup — `screenshots/14-settings-storage.png`

The workspace is an ordinary folder; Settings → Storage shows its path and
opens it in your file manager. _Free up space_ removes only the prepared
audio — working copies the app rebuilds when needed; recordings, transcripts,
and protocols are untouched. _Back up now_ writes the whole workspace as an
ordinary folder for a drive. Downloaded models and prepared audio are left
out of a backup on purpose: both are rebuilt when needed.

## What to avoid on this page

- Do not imply a setup wizard exists. There isn't one; setup is two visits to
  Settings, and the page should say that plainly.
- Do not soften the server section. What is sent where is the one privacy
  decision in the product; it deserves the plainest sentences on the page.
- No download sizes in the copy text. They change per model and are shown in
  the app; quoting them here goes stale.
