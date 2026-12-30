# Website material

Everything here is for the public website: page copy in `copy/`, screenshots
in `screenshots/`, and the tooling that produces the screenshots in `demo/`.
All meetings, people, and projects shown are fictional, seeded by
`demo/seed.py`. No real workspace data may ever appear in a screenshot.

## Structure

- `copy/intro.md` — introduction page: headline, body, honest status line.
- `copy/workflow.md` — the six workflow steps, each naming its screenshot.
- `copy/styles.md` — the three protocol styles and custom styles.
- `copy/settings.md` — the five settings sections, one screenshot each.
- `copy/manual.md` — the reference page: first setup, speaker differentiation,
  own servers, names & terms, storage. Complements workflow.md and
  settings.md rather than repeating them.
- `screenshots/` — 15 PNGs, dark theme, captured from the running app.
- `screenshots/light/` — the same views in light theme (a subset: start,
  projects, transcript, protocol editor), for a website theme switch.
- `videos/` — local only, not committed (the repo gitignores all media
  binaries). Two captioned walkthroughs in light theme: `first-setup.mp4`
  (16 s) and `recording-to-protocol.mp4` (35 s). No narration; the captions
  carry the explanation, so they work muted. Upload them to the website host
  from this folder.
- `demo/seed.py` — builds the fictional demo workspace (projects, meetings,
  recordings, transcripts, protocols, vocabulary) inside a data directory.
- `demo/capture.sh` — relaunches the app per view and captures its window.
- `demo/windows.py` — lists windows with their process ids (used by
  capture.sh to find the window it just launched).

## The demo workspace

The app reads `LOCALOG_DATA_DIR` at launch and uses that directory instead of
its real workspace; `LOCALOG_START_VIEW` names the view to open (for example
`recording-review:<meeting-id>` or `settings:Models`). Both are read by the
app itself, so the webview never needs environment access.

The data directory must live inside the app's own application-data folder
(`~/Library/Application Support/app.localog.desktop/` on macOS): the audio
player can only serve files from there. One exception is the storage
screenshot, which prints the workspace path — see below.

## Re-seeding

1. Launch the app once with `LOCALOG_DATA_DIR=<dir>` so it creates the
   database schema, then quit it.
2. Run `python3 website/demo/seed.py <dir> --models-dir <models-dir>`. The
   models directory is symlinked into the demo workspace so the Models page
   shows real installed states.
3. Seed.py is not idempotent: use a fresh directory, or delete the previous
   projects and database rows, before running it again.

The seeded audio is synthesized speech-like noise of the right length, so
waveforms and players look alive without containing real voices.

## Re-capturing

`website/demo/capture.sh [output-dir] [name-filter]` captures all 15 views,
or only those whose name contains the filter. It needs the debug binary at
`src-tauri/target/debug/localog` and a running frontend dev server.

The storage screenshot (`14-settings-storage`) shows the workspace path, so
it runs against a copy of the demo directory at a neutral path
(`/Users/Shared/localog-demo` by default, override with
`LOCALOG_NEUTRAL_DATA_DIR`). Copy the seeded directory there before
capturing: `cp -R <demo-dir> /Users/Shared/localog-demo`. A path containing
the capturing person's home directory must never be committed.

Without `LOCALOG_THEME` the theme follows the system appearance; the main set
was captured in dark mode. A capture run can force a theme for its own window
only, without writing the choice to localStorage (which is shared with the
real app on the same machine):

```sh
LOCALOG_THEME=light website/demo/capture.sh website/screenshots/light 07-transcript
```

## Videos (local only, not committed)

The videos are annotated cuts, not live click-throughs: each view is recorded
separately, then cut together with highlight rings and captions.

1. Record scenes with `website/demo/record-scene.sh <out-dir> <name> <view>
[seconds]` (ffmpeg screen capture, cropped to the app window; refuses to
   record if the app window never appears).
2. Draw the highlight rings with `website/demo/make-rings.py <out-dir>`
   (Pillow; coordinates in `RINGS` are frame pixels measured from a still).
3. Assemble in FilmCraft headless (`filmcraft-cli run script.jsonl`): one
   1440x940@30 sequence, scenes on V1 back to back, ring PNGs on V2 for the
   scene's duration, caption tracks C1 (card text, centered) and C2 (step
   text, bottom), then `file.exportMedia` with `burnCaptions: true` as h264.
   The CLI binary is not part of this repository.
