#!/usr/bin/env python3
"""Seed a demo workspace for screenshots and website material.

The demo workspace is a normal LocaLog data directory that the app created
once (run the app a single time with LOCALOG_DATA_DIR pointing here, then
quit). This script fills it with synthetic English projects, meetings,
transcripts and protocols so every list and view looks alive in screenshots.

Nothing here is produced by the real pipeline; the rows imitate its shape so
the interface reads them like any other workspace. All content is fictional.

Usage:
    python3 website/demo/seed.py <data-dir> [--models-dir <path>]

--models-dir symlinks the given model directory into the demo workspace so
model cards show as installed. Recordings are synthesized WAV files with speech-like babble,
here, so no external tools are needed.
"""

import hashlib
import json
import os
import sqlite3
import struct
import sys
import time
import uuid
from pathlib import Path

APP_VERSION = "0.0.3"
WHISPER_DIGEST = "sha256:60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"
LOCAL_MODEL_DIGEST = "sha256:37ae482d336108d23516fa35e8e0c4126688d81018b87178a18d752a1357814f"
FFMPEG_VERSION = "ffmpeg version 8.1.2"


def uuid7() -> str:
    """A UUIDv7, the shape the app's own ids use (time-ordered)."""
    ms = int(time.time() * 1000) & 0xFFFFFFFFFFFF
    raw = bytearray(os.urandom(16))
    raw[0] = (ms >> 40) & 0xFF
    raw[1] = (ms >> 32) & 0xFF
    raw[2] = (ms >> 24) & 0xFF
    raw[3] = (ms >> 16) & 0xFF
    raw[4] = (ms >> 8) & 0xFF
    raw[5] = ms & 0xFF
    raw[6] = 0x70 | (raw[6] & 0x0F)
    raw[8] = 0x80 | (raw[8] & 0x3F)
    return str(uuid.UUID(bytes=bytes(raw)))


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def ms(date: str, hour: int = 18) -> int:
    import datetime

    moment = datetime.datetime.strptime(f"{date} {hour:02d}:00", "%Y-%m-%d %H:%M")
    return int(moment.timestamp() * 1000)


def write(path: Path, data: bytes) -> tuple[str, int]:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return sha256_file(path), len(data)


def synthetic_audio(path: Path, seconds: int, rate: int = 16000) -> None:
    """A mono 16-bit PCM WAV of speech-like babble: noise syllables with
    envelopes and pauses, tiled in blocks of varying loudness, so waveforms
    and players look like a real conversation. Deterministic (seeded)."""
    import array
    import math
    import random

    rng = random.Random(20261230)

    def babble_block(gain: float, block_seconds: int = 10) -> bytes:
        samples = array.array("h")
        produced = 0
        target = block_seconds * rate
        while produced < target:
            syllable = int(rate * rng.uniform(0.06, 0.16))
            pause = int(rate * rng.uniform(0.04, 0.25))
            for i in range(syllable):
                envelope = math.sin(math.pi * i / syllable) ** 2
                samples.append(int(rng.uniform(-1, 1) * 32767 * gain * envelope))
            samples.extend([0] * pause)
            produced += syllable + pause
        return samples.tobytes()

    blocks = [babble_block(gain) for gain in (0.55, 0.85, 0.4, 0.7, 0.5, 0.9)]
    data_bytes = seconds * rate * 2
    header = struct.pack(
        "<4sI4s4sIHHIIHH4sI",
        b"RIFF", 36 + data_bytes, b"WAVE", b"fmt ", 16, 1, 1, rate, rate * 2, 2, 16,
        b"data", data_bytes,
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "wb") as handle:
        handle.write(header)
        remaining = data_bytes
        index = 0
        while remaining > 0:
            block = blocks[index % len(blocks)]
            step = min(remaining, len(block))
            handle.write(block[:step])
            remaining -= step
            index += 1


class Seed:
    def __init__(self, root: Path):
        self.root = root
        self.db = sqlite3.connect(root / "localog.sqlite3")
        self.db.execute("PRAGMA foreign_keys = ON")

    def meeting_dir(self, project_id: str, meeting_id: str) -> Path:
        return self.root / "projects" / project_id / "meetings" / meeting_id

    def add_project(self, name: str, description: str, style: str, date: str) -> str:
        project_id = f"project-{uuid7()}"
        self.db.execute(
            "INSERT INTO projects (id, name, description, default_language, default_style_id,"
            " created_at_ms, updated_at_ms) VALUES (?,?,?,?,?,?,?)",
            (project_id, name, description, "en", style, ms(date), ms(date)),
        )
        return project_id

    def add_meeting(
        self,
        project_id: str,
        title: str,
        date: str,
        lifecycle: str,
        style: str,
        duration_label: str,
    ) -> str:
        meeting_id = f"meeting-{uuid7()}"
        self.db.execute(
            "INSERT INTO meetings (id, project_id, title, occurred_at, lifecycle, language,"
            " style_id, duration_label, created_at_ms, updated_at_ms) VALUES (?,?,?,?,?,?,?,?,?,?)",
            (meeting_id, project_id, title, date, lifecycle, "en", style, duration_label,
             ms(date), ms(date)),
        )
        return meeting_id

    def add_recording(
        self, project_id: str, meeting_id: str, name: str, seconds: int, date: str
    ) -> tuple[str, str]:
        """Generate silent audio of the right length and register it. Returns
        (recording_id, source_checksum)."""
        recording_id = f"recording-{uuid7()}"
        meeting = self.meeting_dir(project_id, meeting_id)
        original = meeting / "recordings" / f"{recording_id}.wav"
        normalized = (
            meeting / "working" / "normalized" / f"{recording_id}-demo0000demo.wav"
        )
        synthetic_audio(original, seconds)
        synthetic_audio(normalized, seconds)
        checksum, byte_count = sha256_file(original), original.stat().st_size
        norm_checksum, norm_bytes = sha256_file(normalized), normalized.stat().st_size
        self.db.execute(
            "INSERT INTO recordings (id, meeting_id, kind, original_name, state, managed_path,"
            " checksum, byte_count, created_at_ms, media_type) VALUES (?,?,?,?,?,?,?,?,?,?)",
            (recording_id, meeting_id, "imported", name, "committed",
             str(original.relative_to(self.root)), checksum, byte_count, ms(date), "audio/wav"),
        )
        self.db.execute(
            "INSERT INTO normalized_media (recording_id, source_checksum, normalized_path,"
            " normalized_checksum, byte_count, duration_ms, audio_codec, sample_rate, channels,"
            " runtime_version, settings_json, created_at_ms) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
            (recording_id, checksum, str(normalized.relative_to(self.root)), norm_checksum,
             norm_bytes, seconds * 1000, "pcm_s16le", 16000, 1, FFMPEG_VERSION,
             json.dumps({"channels": 1, "codec": "pcm_s16le", "container": "wav",
                         "sampleRate": 16000}),
             ms(date)),
        )
        return recording_id, checksum

    def add_transcript(
        self,
        project_id: str,
        meeting_id: str,
        recording_id: str,
        source_checksum: str,
        segments: list[dict],
        speakers: int,
        date: str,
    ) -> str:
        revision_id = f"transcript-{uuid7()}"
        meeting = self.meeting_dir(project_id, meeting_id)
        artifact = meeting / "transcripts" / "revisions" / f"{revision_id}.json"
        document = {
            "schemaVersion": 1,
            "meetingId": meeting_id,
            "revisionId": revision_id,
            "language": "en",
            "speakerResolution": "resolved",
            "segments": segments,
        }
        data = json.dumps(document, ensure_ascii=False, indent=2).encode()
        checksum, byte_count = write(artifact, data)
        self.db.execute(
            "INSERT INTO transcript_revisions (id, meeting_id, recording_id, ordinal,"
            " artifact_path, checksum, byte_count, language, provider, runtime_version,"
            " model_digest, settings_json, source_checksum, app_version, created_at_ms)"
            " VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (revision_id, meeting_id, recording_id, 1, str(artifact.relative_to(self.root)),
             checksum, byte_count, "en", "whisper.cpp", "whisper.cpp version: 1.9.2",
             WHISPER_DIGEST,
             json.dumps({"expectedSpeakers": speakers, "language": "en", "languageCode": "en",
                         "normalization": {"channels": 1, "codec": "pcm_s16le",
                                           "container": "wav", "sampleRate": 16000},
                         "separateSpeakers": True, "timestamps": "segments"}),
             source_checksum, APP_VERSION, ms(date)),
        )
        working = meeting / "transcripts" / "working.json"
        work_checksum, work_bytes = write(working, data)
        self.db.execute(
            "INSERT INTO transcript_working (meeting_id, base_revision_id, artifact_path,"
            " checksum, byte_count, updated_at_ms) VALUES (?,?,?,?,?,?)",
            (meeting_id, revision_id, str(working.relative_to(self.root)), work_checksum,
             work_bytes, ms(date)),
        )
        return revision_id

    def add_protocol(
        self,
        project_id: str,
        meeting_id: str,
        transcript_revision_id: str,
        transcript_checksum: str,
        style: str,
        style_revision: str,
        markdown: str,
        status: str,
        date: str,
    ) -> str:
        revision_id = f"protocol-{uuid7()}"
        meeting = self.meeting_dir(project_id, meeting_id)
        artifact = meeting / "protocols" / "revisions" / f"{revision_id}.md"
        checksum, byte_count = write(artifact, markdown.encode())
        self.db.execute(
            "INSERT INTO protocol_revisions (id, meeting_id, transcript_revision_id, ordinal,"
            " artifact_path, checksum, byte_count, status, provider, runtime_version,"
            " model_digest, settings_json, style_id, style_revision, vocabulary_revision,"
            " transcript_checksum, app_version, created_at_ms) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (revision_id, meeting_id, transcript_revision_id, 1,
             str(artifact.relative_to(self.root)), checksum, byte_count, status, "llama.cpp",
             "llama.cpp", LOCAL_MODEL_DIGEST,
             json.dumps({"contextTokens": 16384, "maximumOutputTokens": 6144,
                         "meetingLanguage": "en", "seed": 42, "temperature": 0.2}),
             style, style_revision,
             "sha256:" + hashlib.sha256(b"").hexdigest(), transcript_checksum, APP_VERSION,
             ms(date)),
        )
        working = meeting / "protocols" / "working.md"
        work_checksum, work_bytes = write(working, markdown.encode())
        self.db.execute(
            "INSERT INTO protocol_working (meeting_id, base_revision_id, reviewed_revision_id,"
            " artifact_path, checksum, byte_count, updated_at_ms, set_aside_json)"
            " VALUES (?,?,?,?,?,?,?,?)",
            (meeting_id, revision_id,
             revision_id if status == "reviewed" else None,
             str(working.relative_to(self.root)), work_checksum, work_bytes, ms(date), "[]"),
        )
        return revision_id

    def add_vocabulary(self, project_id: str, term: str, category: str, note: str, date: str):
        self.db.execute(
            "INSERT INTO vocabulary_entries (id, term, preferred_spelling, category,"
            " aliases_json, note, scope, project_id, enabled, revision, updated_at_ms)"
            " VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            (f"vocab-{uuid7()}", term, term, category, "[]", note, "Project", project_id,
             1, 1, ms(date)),
        )


def segments(turns: list[tuple[int, int, str, str, bool, list[str]]]) -> list[dict]:
    """Build segment dicts from (start_s, end_s, speaker, text, needs_review, uncertain)."""
    result = []
    for index, (start, end, speaker, text, review, uncertain) in enumerate(turns, start=1):
        segment = {
            "id": f"segment-{uuid.uuid4().hex[:8]}-{index:04d}",
            "startMs": start * 1000,
            "endMs": end * 1000,
            "speaker": speaker,
            "text": text,
            "needsReview": review,
        }
        if uncertain:
            segment["uncertainWords"] = uncertain
        result.append(segment)
    return result


BOARD_TURNS = [
    (0, 112, "Anna", "Good evening, everyone. Thanks for coming. Our main items tonight are the roof repair budget, the spring fair date, and volunteer hours for the winter program.", False, []),
    (112, 220, "Ben", "The roof quote came in at eighteen thousand four hundred dollars, which is about twelve percent over what we budgeted in September.", False, []),
    (220, 325, "Anna", "That is over budget, but the quote includes the gutter replacement we added after the last storm.", False, []),
    (325, 490, "David", "The gutters are the urgent part. If we wait until spring, the water damage in the storage room gets worse.", False, []),
    (490, 665, "Ben", "I can move six thousand from the furniture reserve, which leaves the roof funded and keeps a small buffer.", False, []),
    (665, 810, "Carla", "The winter program starts January tenth either way. We have twelve volunteers confirmed so far.", False, []),
    (810, 930, "Anna", "Twelve is enough for the first two weeks. Can we ask for two more in the next newsletter?", False, []),
    (930, 1082, "Carla", "Yes, I will draft the request this week.", False, []),
    (1082, 1280, "David", "The scaffolding company can start on January fifth, weather permitting.", True, ["scaffolding"]),
    (1280, 1425, "Ben", "So the decision tonight: approve the roof quote at eighteen thousand four hundred, funded from the reserve.", False, []),
    (1425, 1570, "Anna", "Agreed. Ben, please sign the contract once the scaffolding date is confirmed.", False, []),
    (1570, 1732, "Carla", "For the spring fair, the fairground office offered us May sixteenth or May twenty-third.", True, ["fairground"]),
    (1732, 1912, "Anna", "May sixteenth conflicts with the school concert. Let us take May twenty-third.", False, []),
    (1912, 2038, "David", "I will book the fairground for May twenty-third and confirm the insurance certificate.", False, []),
    (2038, 2040, "Anna", "Then we are done for tonight. Thanks everyone, and have a good evening.", False, []),
]

BOARD_PROTOCOL = """# Board Meeting — Riverside Community Center

Date: December 2, 2026 · 34 min

## Participants

### Riverside Community Center board

- Anna Keller — chair
- Ben Ortiz — treasurer
- Carla Nguyen — program lead
- David Okafor — facilities

## Discussion

### 1. Roof repair budget

The roof repair quote came in at $18,400, about twelve percent over the September budget. The quote includes the gutter replacement added after the last storm. David reported that the gutters are the urgent part: waiting until spring would worsen the water damage in the storage room.

Ben proposed moving $6,000 from the furniture reserve, which funds the roof and keeps a small buffer.

**Decision:** the board approved the roof quote at $18,400, funded from the furniture reserve. Ben signs the contract once the scaffolding date is confirmed.

### 2. Winter program volunteers

The winter program starts on January 10 regardless of the roof work. Twelve volunteers are confirmed so far, which covers the first two weeks. Carla will draft a request for two additional volunteers for the next newsletter.

### 3. Spring fair date

The fairground office offered May 16 or May 23. May 16 conflicts with the school concert, so the board chose May 23. David books the fairground and confirms the insurance certificate.

## Next steps

| Task | Responsible |
| :--- | :--- |
| Sign the roof contract once the scaffolding date is confirmed | Ben |
| Draft the volunteer request for the next newsletter | Carla |
| Book the fairground for May 23 and confirm the insurance certificate | David |

## Dates and appointments

- Scaffolding starts January 5, weather permitting.
- Winter program starts January 10.
- Spring fair: May 23.
- Next board meeting: January 13.
"""

VOLUNTEER_TURNS = [
    (0, 95, "Anna", "Thanks for coming, everyone. Tonight is just about the winter program shifts and the training session.", False, []),
    (95, 210, "Carla", "The Tuesday and Thursday evening shifts are covered. Saturday mornings still need two more people.", False, []),
    (210, 330, "Emma", "I can take one Saturday a month. The training session on January seventh works for me as well.", False, []),
    (330, 470, "Carla", "The training covers the check-in desk and the coffee corner. It takes about an hour.", False, []),
    (470, 590, "Anna", "Should we put the training before or after the first program week?", False, []),
    (590, 720, "Emma", "Before, definitely. January seventh gives everyone time to ask questions.", False, []),
    (720, 880, "Carla", "The snack rota is full except for the last Saturday of January.", True, ["rota"]),
    (880, 1010, "Anna", "I will ask at the board meeting whether the café can sponsor that week.", False, []),
    (1010, 1180, "Carla", "Perfect. I will send the shift plan with the newsletter on Friday.", False, []),
    (1180, 1320, "Anna", "Great. Thanks everyone — see you at the training.", False, []),
]

REPAIR_TURNS = [
    (0, 130, "Mara", "Welcome to the December repair café. We have twenty-three items on the list today, which is a record.", False, []),
    (130, 260, "Jonas", "Mostly lamps and toasters again. The queue moved faster than last month.", False, []),
    (260, 410, "Priya", "The blue lamp from last month came back — the switch failed again. I think we need a different part.", True, ["switch"]),
    (410, 560, "Mara", "Then let us order the better switches this time instead of the cheap ones.", False, []),
    (560, 700, "Jonas", "I will check the supplier list tonight and order twenty.", False, []),
    (700, 860, "Priya", "The tool library inventory is due next week. We are missing three cordless drills.", False, []),
    (860, 1010, "Mara", "Two came back late from the school workshop. I will call them tomorrow.", False, []),
    (1010, 1180, "Jonas", "For the inventory we should also label the new shelves before January.", False, []),
    (1180, 1350, "Priya", "I can print labels this week if someone sends me the list.", True, ["labels"]),
    (1350, 1520, "Mara", "Jonas, can you send Priya the shelf list?", False, []),
    (1520, 1700, "Jonas", "Yes, tomorrow morning.", False, []),
    (1700, 1900, "Mara", "The next café is January ninth. Same room, same hours.", False, []),
    (1900, 2080, "Priya", "Someone brought cake today — thank you, that was lovely.", False, []),
    (2080, 2460, "Mara", "Then we close for today. Thanks all, and happy holidays.", False, []),
]

REPAIR_PROTOCOL = """### Summary

- December repair café with 23 items, a record turnout.
- Main topics: a recurring lamp switch failure, missing cordless drills, shelf labels for the tool library.
- Next café: January 9, same room and hours.

### Discussion

- Most items were lamps and toasters; the queue moved faster than last month.
- The blue lamp returned with a failed switch again; the team wants better switches instead of the cheap ones. Jonas orders twenty from the supplier list.
- Three cordless drills are missing from the tool library; two are late from the school workshop, Mara calls them.
- The inventory is due next week; new shelves should be labeled before January. Priya prints labels once Jonas sends the shelf list.
- Someone brought cake; thanks were passed on.

### Next steps

- Jonas orders twenty better switches and sends Priya the shelf list (tomorrow morning).
- Mara calls the school workshop about the two late drills (tomorrow).
- Priya prints the shelf labels once the list arrives (this week).
- Next repair café: January 9.
"""


def main() -> None:
    args = sys.argv[1:]
    if not args:
        sys.exit(__doc__)
    root = Path(args[0]).resolve()
    models_dir = None
    index = 1
    while index < len(args):
        if args[index] == "--models-dir":
            models_dir = Path(args[index + 1]).resolve()
            index += 2
        else:
            sys.exit(f"unknown argument: {args[index]}")
    if not (root / "localog.sqlite3").exists():
        sys.exit(
            f"no database at {root}/localog.sqlite3 — run the app once with "
            f"LOCALOG_DATA_DIR={root} first, then quit it."
        )
    if models_dir and models_dir.is_dir():
        link = root / "models"
        if not link.exists():
            link.symlink_to(models_dir)
            print(f"linked models -> {models_dir}")

    seed = Seed(root)

    riverside = seed.add_project(
        "Riverside Community Center",
        "Renovation and program planning for the community center.",
        "style-formal",
        "2026-11-20",
    )
    repair = seed.add_project(
        "Neighborhood Repair Café",
        "Monthly repair café and tool library.",
        "style-working-note",
        "2026-11-22",
    )

    # Board meeting: fully worked through, protocol reviewed.
    m1 = seed.add_meeting(riverside, "Board meeting — December 2", "2026-12-02",
                          "reviewed", "style-formal", "34 min")
    r1, c1 = seed.add_recording(riverside, m1, "board-meeting-dec-02.wav", 34 * 60, "2026-12-02")
    t1 = seed.add_transcript(riverside, m1, r1, c1, segments(BOARD_TURNS), 4, "2026-12-02")
    t1_checksum = seed.db.execute(
        "SELECT checksum FROM transcript_revisions WHERE id=?", (t1,)).fetchone()[0]
    seed.add_protocol(riverside, m1, t1, t1_checksum, "style-formal", "style-formal@2",
                      BOARD_PROTOCOL, "reviewed", "2026-12-03")

    # Volunteer coordination: transcribed, no protocol yet.
    m2 = seed.add_meeting(riverside, "Volunteer coordination — December 9", "2026-12-09",
                          "transcript_ready", "style-formal", "22 min")
    r2, c2 = seed.add_recording(riverside, m2, "volunteer-coordination-dec-09.wav", 22 * 60, "2026-12-09")
    seed.add_transcript(riverside, m2, r2, c2, segments(VOLUNTEER_TURNS), 3, "2026-12-09")

    # Spring fair planning: recording imported, not yet transcribed.
    m3 = seed.add_meeting(riverside, "Spring fair planning — December 16", "2026-12-16",
                          "source_ready", "style-formal", "18 min")
    seed.add_recording(riverside, m3, "spring-fair-planning-dec-16.wav", 18 * 60, "2026-12-16")

    # Repair café: protocol drafted as an internal working note.
    m4 = seed.add_meeting(repair, "Repair Café — December 5", "2026-12-05",
                          "protocol_draft", "style-working-note", "41 min")
    r4, c4 = seed.add_recording(repair, m4, "repair-cafe-dec-05.wav", 41 * 60, "2026-12-05")
    t4 = seed.add_transcript(repair, m4, r4, c4, segments(REPAIR_TURNS), 3, "2026-12-05")
    t4_checksum = seed.db.execute(
        "SELECT checksum FROM transcript_revisions WHERE id=?", (t4,)).fetchone()[0]
    seed.add_protocol(repair, m4, t4, t4_checksum, "style-working-note", "style-working-note@1",
                      REPAIR_PROTOCOL, "draft", "2026-12-05")

    # A freshly created meeting with nothing yet.
    seed.add_meeting(repair, "Tool library inventory — December 12", "2026-12-12",
                     "draft", "style-working-note", "")

    seed.add_vocabulary(riverside, "Riverside Community Center", "name",
                        "Official name of the community center.", "2026-11-20")
    seed.add_vocabulary(riverside, "fairground", "place",
                        "The municipal fairground office books the spring fair.", "2026-12-02")
    seed.add_vocabulary(riverside, "winter program", "program",
                        "The weekly evening program running January to March.", "2026-12-02")
    seed.add_vocabulary(repair, "Repair Café", "name",
                        "Monthly volunteer repair event.", "2026-11-22")
    seed.add_vocabulary(repair, "tool library", "place",
                        "The lending shelf for tools at the repair café.", "2026-11-22")

    now = int(time.time() * 1000)
    seed.db.execute(
        "INSERT OR REPLACE INTO app_settings (key, value, updated_at_ms) VALUES (?, ?, ?)",
        ("generation.model", "gemma4-12b", now),
    )
    seed.db.execute(
        "INSERT OR REPLACE INTO app_settings (key, value, updated_at_ms) VALUES (?, ?, ?)",
        ("generation.backend", "bundled", now),
    )
    seed.db.execute(
        "INSERT OR REPLACE INTO workspace_state (key, value, updated_at_ms) VALUES (?, ?, ?)",
        ("active_meeting_id", m1, now),
    )
    seed.db.execute(
        "INSERT OR REPLACE INTO workspace_state (key, value, updated_at_ms) VALUES (?, ?, ?)",
        ("active_route", "transcript", now),
    )
    seed.db.commit()
    print(f"seeded demo workspace at {root}")
    print(f"  projects: Riverside Community Center, Neighborhood Repair Café")
    print(f"  meetings: {m1} (board, reviewed) opens first")


if __name__ == "__main__":
    main()
