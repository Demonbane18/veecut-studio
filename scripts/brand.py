#!/usr/bin/env python3
"""Makes VeeCut's icons and the picture of its name from the SVGs in crates/veecut-studio/assets/brand.

usage: uv run --with resvg-py --with pillow python scripts/brand.py

  scripts/VeeCut.icns   the Mac app; needs iconutil, so this script runs on a Mac
  icon.png              the window icon on Windows and Linux, the tile almost filling it
  icon-mac.png          the Dock icon when the editor is started without its app bundle
  word.png              mark and name for dark backgrounds, 22 points high at three pixels a point
  mark.png              the mark alone, the way home in the editor, 20 points high

Change the logo in the SVGs, run this again, and commit what it makes.
"""

import io
import re
import subprocess
import tempfile
from pathlib import Path

import resvg_py
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
BRAND = ROOT / "crates/veecut-studio/assets/brand"
# Points and pixels per point. macOS 27 puts every app that has its own 16x16 or 32x32 picture for
# plain screens into a grey box at that size. Without them it scales a bigger one, with no box.
PICTURES = [(16, 2), (32, 2), (128, 1), (128, 2), (256, 1), (256, 2), (512, 1), (512, 2)]
# Up to this many pixels the big drawing gets muddy, and the small one is used.
SMALL = 32
# The part of the 1024 canvas that icon.png shows: the 824 tile with about 4 percent around it.
CLOSE = "64 64 896 896"


def draw(path, view=None, **size):
    """An SVG as a picture, drawn at its final size and not scaled down. view shows only a part."""
    text = path.read_text()
    if view:
        width, height = view.split()[2:]
        frame = f'width="{width}" height="{height}" viewBox="{view}"'
        text = re.sub(r'width="\S+" height="\S+" viewBox="[^"]+"', frame, text, count=1)
    data = resvg_py.svg_to_bytes(svg_string=text, **size)
    return Image.open(io.BytesIO(bytes(data))).convert("RGBA")


def icns(output):
    with tempfile.TemporaryDirectory() as folder:
        iconset = Path(folder) / "VeeCut.iconset"
        iconset.mkdir()
        for points, scale in PICTURES:
            pixels = points * scale
            drawing = "icon-small.svg" if pixels <= SMALL else "icon.svg"
            name = f"icon_{points}x{points}" + ("@2x" if scale == 2 else "")
            draw(BRAND / drawing, width=pixels).save(iconset / f"{name}.png")
        subprocess.run(["iconutil", "-c", "icns", iconset, "-o", output], check=True)


def main():
    icns(ROOT / "scripts/VeeCut.icns")
    draw(BRAND / "icon.svg", CLOSE, width=256).save(BRAND / "icon.png", optimize=True)
    draw(BRAND / "icon.svg", width=256).save(BRAND / "icon-mac.png", optimize=True)
    word = draw(BRAND / "lockup.svg", height=22 * 3)
    word.crop(word.getbbox()).save(BRAND / "word.png", optimize=True)
    draw(BRAND / "mark.svg", height=20 * 3).save(BRAND / "mark.png", optimize=True)


if __name__ == "__main__":
    main()
