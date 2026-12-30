# Settings page copy

Audience: someone evaluating what they would have to configure and what the
app decides for them. One screenshot per section, in the order below.

---

Settings has five sections. Almost everything has a working default. The two
things worth your attention are the protocol model (Models) and where your
data lives (Storage).

## General

![General settings](../screenshots/11-settings-general.png)

The language the app itself is written in (eight are shipped), separate from
the language of each meeting, and the export format the protocol editor
offers first. Both are preferences, not workflow decisions.

## Models

![Model settings](../screenshots/12-settings-models.png)

The model that writes protocol drafts. LocaLog reports how much memory this
computer has and recommends a size class; the list says what each model is,
who makes it, what it costs in download and memory, and whether it is
installed. Downloads happen once and stay on this device; installed models
can be removed again from the same card.

Two things the page also says, and means: a model that fits your memory can
still write a weak protocol, so review the first draft; and a model can be a
file you already have — the Models page finds GGUF files on this computer and
offers them. Instead of a local model, an OpenAI-compatible endpoint can be
connected; its API key is stored in the system keychain, not in the workspace.

## Transcription

![Transcription settings](../screenshots/13-settings-transcription.png)

Three quality presets — Fast, Balanced, Accurate — trading speed and memory
against accuracy. The chosen model downloads on first use and stays. Speaker
differentiation is optional: when on, the transcript labels who spoke; it
never blocks a transcript, and labels stay editable during review. Advanced
details holds the runtime configuration for people who need it.

## Storage

![Storage settings](../screenshots/14-settings-storage.png)

Where the workspace lives: an ordinary folder inside the app's data directory,
openable in the Finder, with a breakdown of what takes the space. "Free up
space" removes only the prepared audio — the mono working copies transcription
is built from — which the app rebuilds whenever needed; recordings,
transcripts and protocols are untouched. Backup writes the whole workspace as
an ordinary folder you can put on a drive.

## Appearance

![Appearance settings](../screenshots/15-settings-appearance.png)

Theme: automatic (follows the Mac), light, or dark.

## Notes for the page builder

- Do not present the defaults as "professional" or "optimized". They are
  defaults; say what they are.
- The storage path in the screenshot is a demo path on purpose. If the page
  shows a path, it should look like the reader's own machine would look, not
  like the author's.
