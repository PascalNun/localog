# Workflow page copy

Audience: someone who read the introduction and wants to know what using the
app actually feels like, step by step. Each step names its screenshot so the
page builder can place them in order.

---

## 1. Projects keep the meetings together — `screenshots/02-projects.png`, `screenshots/03-project.png`

A project is a folder for one effort: a community center's board work, a
repair café's monthly events. It holds its meetings and its defaults — the
language meetings are held in, the protocol style used most often, and the
names and terms that belong to this project.

The project page lists every meeting with its state: recording waiting,
transcript ready, protocol drafted, reviewed. Durations and dates are visible
at a glance.

## 2. A meeting starts with audio — `screenshots/04-new-meeting.png`, `screenshots/05-meeting-source.png`

A new meeting takes a title, a date, and its audio. You either import an
existing recording (a file from a phone, a call recorder, a dictation app) or
record live: LocaLog captures the microphone and, with the macOS permission
granted, the system audio, so an online call is recorded as both sides hear
it.

The original file is copied into the workspace and never modified. Everything
the app derives from it — prepared audio, transcript, protocol — is a separate
artifact that can be rebuilt or deleted without touching the original.

## 3. The recording review decides what counts — `screenshots/06-recording-review.png`

Before transcribing, you can trim the start and end and mark passages to leave
out: the small talk before the meeting began, the fire alarm in the middle.
The waveform shows where speech actually is.

These edits are a description, not a cut. The recording itself stays whole;
the edits are applied only when the working audio for transcription is built,
and they can be changed until then.

## 4. The transcript is reviewed, not trusted — `screenshots/07-transcript.png`

Transcription runs locally and takes roughly the length of the meeting on an
average machine. When it finishes, you get a transcript with speaker labels
and a player that jumps to any passage.

Passages the model was unsure about are marked — "Show unclear passages"
lists them. Names are the classic failure: the transcript offers the names it
heard, and your project's Names & terms list (`screenshots/11-vocabulary.png`)
tells it how to spell them. Speakers can be renamed once and stay renamed.
Every segment is editable; nothing is locked because a model produced it.

## 5. The protocol is a draft you finish — `screenshots/08-protocol-formal.png`, `screenshots/09-protocol-working-note.png`

With the transcript settled, you pick a protocol style and generate. A local
language model reads the transcript and writes the draft in seconds to a
couple of minutes, depending on the model and the meeting's length.

The draft appears in an editor next to the transcript, so you can check a
claim against what was actually said. Sections the style requires are listed
in the inspector; when the draft is yours, you mark it reviewed. Export
offers PDF, DOCX, Markdown and plain text; the default format is a setting.

Generating again is cheap and non-destructive: each run creates a new
revision, and earlier revisions stay restorable.

## What to avoid on this page

- No step should promise a result the review step exists to catch. The honest
  sequence is: model proposes, human disposes.
- Do not show the generation as instant. It is not; say what it depends on.
