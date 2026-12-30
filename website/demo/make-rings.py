#!/usr/bin/env python3
"""Draw the subtle highlight rings used in the website videos.

Each ring is a full-frame transparent PNG (1440x940, the video frame size)
with a rounded rectangle at the given coordinates, so placing it on an upper
video track highlights exactly one UI element. Coordinates are frame pixels,
measured from a still of the scene being annotated.

Usage: python3 website/demo/make-rings.py <out-dir>
"""
import sys
from pathlib import Path

from PIL import Image, ImageDraw

ACCENT = (180, 83, 9, 235)   # warm amber, ~90% opacity
GLOW = (180, 83, 9, 55)      # soft outer glow
WIDTH, HEIGHT = 1440, 940

# name -> (x0, y0, x1, y1) in frame pixels
RINGS = {
    "ring-projects": (360, 338, 1376, 392),        # first project row
    "ring-newmeeting": (424, 536, 962, 796),       # import drop zone
    "ring-review": (395, 248, 1012, 418),          # waveform track
    "ring-transcript": (918, 380, 1062, 414),      # "Show unclear passages"
    "ring-protocol": (365, 350, 1045, 460),        # document header
    "ring-transcription": (600, 420, 1375, 665),   # quality preset rows
    "ring-models": (600, 540, 1375, 710),          # recommended model card
}


def main() -> None:
    out = Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    out.mkdir(parents=True, exist_ok=True)
    for name, (x0, y0, x1, y1) in RINGS.items():
        im = Image.new("RGBA", (WIDTH, HEIGHT), (0, 0, 0, 0))
        d = ImageDraw.Draw(im)
        d.rounded_rectangle([x0 - 5, y0 - 5, x1 + 5, y1 + 5], radius=19,
                            outline=GLOW, width=8)
        d.rounded_rectangle([x0, y0, x1, y1], radius=14, outline=ACCENT, width=3)
        im.save(out / f"{name}.png")
        print(f"{name}.png")


if __name__ == "__main__":
    main()
