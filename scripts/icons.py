#!/usr/bin/env python3
"""Makes Studio's icon fonts: Phosphor, regular and fill, with only the icons Studio draws.

usage: uv run --with fonttools python scripts/icons.py [--prune] [NAME ...]

NAME is an icon's name on https://phosphoricons.com, such as `scissors`. It is added to the list
in crates/veecut-studio/src/icons.rs, and the fonts are made again from that list. Without a name
it only makes them again: do that after deleting a line, or after a merge conflict (keep the lines
of both sides). --prune drops the icons that neither Studio nor the engine's actions name.

Phosphor comes from npm at a pinned version. PHOSPHOR=web-2.1.2.tgz uses a copy you have.
"""

import hashlib
import io
import json
import os
import re
import sys
import tarfile
import urllib.request
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

URL = "https://registry.npmjs.org/@phosphor-icons/web/-/web-2.1.2.tgz"
SHA256 = "40e3096099ca818c047979cece6a3764944d5200c67b64092f7bcd8bcd1d2b08"
ROOT = Path(__file__).resolve().parent.parent
STUDIO = ROOT / "crates/veecut-studio"
LIST = STUDIO / "src/icons.rs"
ACTIONS = ROOT / "crates/veecut-engine/src/actions"
FONTS = {"regular/Phosphor.ttf": "Phosphor.ttf", "fill/Phosphor-Fill.ttf": "Phosphor-Fill.ttf"}
BLOCK = re.compile(r"(?<=^icons! \{\n).*?(?=^\})", re.M | re.S)


def constant(name):
    return name.upper().replace("-", "_")


def package():
    copy = os.environ.get("PHOSPHOR")
    data = Path(copy).read_bytes() if copy else urllib.request.urlopen(URL).read()
    if hashlib.sha256(data).hexdigest() != SHA256:
        sys.exit(f"{copy or URL} is not the Phosphor package this script was written for")
    return tarfile.open(fileobj=io.BytesIO(data))


def used(names):
    studio = "\n".join(path.read_text() for path in (STUDIO / "src").rglob("*.rs"))
    drawn = set(re.findall(r"\bIcon::([A-Z0-9_]+)", studio))
    asked = set()
    for path in ACTIONS.rglob("*.rs"):
        asked.update(re.findall(r'"([a-z0-9-]+)"', path.read_text()))
    return {name for name in names if constant(name) in drawn or name in asked}


def main(arguments):
    source = LIST.read_text()
    names = set(re.findall(r'"([a-z0-9-]+)"', BLOCK.search(source).group()))
    names.update(argument for argument in arguments if argument != "--prune")
    if "--prune" in arguments:
        names = used(names)

    phosphor = package()
    read = lambda name: phosphor.extractfile(f"package/{name}").read()
    codes = {}
    for icon in json.loads(read("src/regular/selection.json"))["icons"]:
        for name in icon["properties"]["name"].split(", "):
            codes[name] = icon["properties"]["code"]
    if unknown := sorted(names - codes.keys()):
        sys.exit("Phosphor has no icon called " + ", ".join(unknown))

    lines = (f'    {constant(n)} "{n}" \'\\u{{{codes[n]:x}}}\',\n' for n in sorted(names))
    LIST.write_text(BLOCK.sub(lambda _: "".join(lines), source, count=1))

    folder = STUDIO / "assets/fonts/Phosphor"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "LICENSE.txt").write_bytes(read("LICENSE"))
    options = subset.Options(layout_features=[], glyph_names=False, notdef_outline=True)
    for path, output in FONTS.items():
        font = TTFont(io.BytesIO(read(f"src/{path}")), recalcTimestamp=False)
        only = subset.Subsetter(options)
        only.populate(unicodes=[codes[name] for name in names])
        only.subset(font)
        # Phosphor's boxes begin at zero, whatever is drawn in them. Saving measures the boxes, and
        # the metrics have to agree, or renderers move every icon to the left, by up to four pixels.
        glyphs = font["glyf"]
        for name, (advance, _) in font["hmtx"].metrics.items():
            glyphs[name].recalcBounds(glyphs)
            font["hmtx"][name] = advance, getattr(glyphs[name], "xMin", 0)
        font.save(folder / output)
    print(f"{len(names)} icons, {sum((folder / f).stat().st_size for f in FONTS.values())} bytes")


if __name__ == "__main__":
    main(sys.argv[1:])
