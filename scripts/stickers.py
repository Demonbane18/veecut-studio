#!/usr/bin/env python3
"""Fetches the sticker pictures `crates/veecut-engine/src/stickers/list.rs` names.

usage: stickers.py [--all]

They are the 3D style of Microsoft's Fluent Emoji (MIT), taken at COMMIT and stored as WebP under
their own file names beside the licence. Fetches what is missing, or everything with --all, and
removes what the list no longer names. Needs Python 3.9 or newer and cwebp.
"""

import json
import re
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
from pathlib import Path

COMMIT = "1ffb34c752ecf5d402f04cfb4b392c77f57c54bc"
REPO = "microsoft/fluentui-emoji"
ROOT = Path(__file__).resolve().parent.parent / "crates/veecut-engine"
FOLDER = ROOT / "assets/stickers"


def get(url):
    with urllib.request.urlopen(url, timeout=60) as answer:
        return answer.read()


def raw(path):
    return get(f"https://raw.githubusercontent.com/{REPO}/{COMMIT}/{urllib.parse.quote(path)}")


def main(again):
    listed = (ROOT / "src/stickers/list.rs").read_text(encoding="utf-8")
    names = re.findall(r'^ +"(\S+_3d(?:_default)?)" "', listed, re.M)
    assert names and len(names) == len(set(names)), "a file is listed twice"
    FOLDER.mkdir(parents=True, exist_ok=True)
    for old in FOLDER.glob("*.webp"):
        if again or old.stem not in names:
            old.unlink()
    tree = json.loads(get(f"https://api.github.com/repos/{REPO}/git/trees/{COMMIT}?recursive=1"))
    assert not tree["truncated"]
    paths = {Path(entry["path"]).stem: entry["path"] for entry in tree["tree"] if entry["path"].endswith(".png")}
    (FOLDER / "LICENSE.txt").write_bytes(raw("LICENSE"))
    for name in names:
        out = FOLDER / f"{name}.webp"
        if out.exists():
            continue
        with tempfile.NamedTemporaryFile(suffix=".png") as png:
            png.write(raw(paths[name]))
            png.flush()
            picture = ["-q", "82", "-alpha_q", "90", "-m", "6", "-sharp_yuv", "-resize", "256", "0"]
            subprocess.run(["cwebp", "-quiet", *picture, png.name, "-o", str(out)], check=True)
    total = sum(path.stat().st_size for path in FOLDER.glob("*.webp"))
    print(f"{len(names)} stickers, {total / 1e6:.2f} MB")


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["--all"]):
        sys.exit(__doc__)
    main(bool(sys.argv[1:]))
