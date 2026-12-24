#!/usr/bin/env python3
"""Writes THIRD_PARTY_NOTICES, which ships beside LICENSE in the macOS and Windows packages.

usage: third-party-notices.py OUTPUT

It holds CREDITS.md and the licence texts of every crate linked into `veecut` and of the fonts,
model, sounds and looks built into it. Fails when one of them has no licence text, or a crate's
licence is not in ACCEPTED. Needs cargo and Python 3.9 or newer.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS = ["aarch64-apple-darwin", "x86_64-pc-windows-msvc"]

# Licences VeeCut may ship under. Read a new one before adding it.
ACCEPTED = {
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CDLA-Permissive-2.0",
    "ISC",
    "MIT",
    "MPL-2.0",
    "OFL-1.1",
    "Ubuntu-font-1.0",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
}

# Texts in licenses/ for crates published without one: the repository they apply to, the licences
# they cover and their files. Copied from objc2 at 7ae07cf, harfrust at d7d1526, nom at 51c3c4e, pulp
# at 5eb07fd and AccessKit at e3d1bcf (its parts from Chromium); rust-dispatch has no licence file
# anywhere.
WITHOUT_FILES = [
    ("https://github.com/AccessKit/accesskit", {"Apache-2.0"}, ["Apache-2.0", "accesskit-chromium"]),
    # The font licences are inside the crate, beside the fonts.
    (
        "https://github.com/emilk/egui/tree/main/crates/epaint_default_fonts",
        {"Apache-2.0", "OFL-1.1", "Ubuntu-font-1.0"},
        ["Apache-2.0"],
    ),
    ("https://github.com/harfbuzz/harfrust", {"MIT"}, ["harfrust", "harfrust-unicode"]),
    ("https://github.com/madsmtm/objc2", {"MIT"}, ["objc2"]),
    ("https://github.com/rust-bakery/nom", {"MIT"}, ["nom"]),
    ("https://github.com/sarah-quinones/pulp/", {"MIT"}, ["pulp"]),
    ("http://github.com/SSheldon/rust-dispatch", {"MIT"}, ["dispatch"]),
    # These read the same for every project.
    (None, {"Apache-2.0"}, ["Apache-2.0"]),
    (None, {"BSL-1.0"}, ["BSL-1.0"]),
    (None, {"Unlicense"}, ["Unlicense"]),
]

LICENCE_NAME = re.compile(r"licen[cs]e|copying|copyright|notice", re.I)
FONTS = {".otf", ".ttc", ".ttf"}
MODELS = {".bin", ".onnx"}
NOT_BUILT = {"benches", "examples", "tests"}


def met(expression, licences):
    """Whether `licences` satisfy an SPDX expression. AND binds tighter than OR, and `/` is an old
    spelling of OR."""
    tokens = re.findall(r"[()]|[^\s()]+", expression.replace("/", " OR "))

    def either():
        result = both()
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            result = both() or result
        return result

    def both():
        result = one()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            result = one() and result
        return result

    def one():
        token = tokens.pop(0)
        if token == "(":
            result = either()
            tokens.pop(0)
            return result
        if tokens and tokens[0] == "WITH":
            tokens.pop(0)
            token += " WITH " + tokens.pop(0)
        return token in licences

    return either() and not tokens


assert met("(MIT OR GPL-2.0) AND OFL-1.1", {"MIT", "OFL-1.1"}) and met("MIT/Apache-2.0", {"MIT"})
assert not met("MIT AND GPL-2.0", {"MIT"}) and not met("MIT WITH Other-exception", {"MIT"})


def licence_files(folder):
    """The licence files under `folder`, and the text files beside its fonts."""
    for path in sorted(folder.rglob("*")):
        if not path.is_file() or NOT_BUILT.intersection(path.relative_to(folder).parts):
            continue
        # Some crates keep the texts of what they build on in a folder: licenses/nemo-Apache-2.0.txt.
        parts = path.relative_to(folder).parts
        named = any(map(LICENCE_NAME.search, parts)) and path.suffix != ".rs"
        if named or (path.suffix == ".txt" and any(p.suffix in FONTS for p in path.parent.iterdir())):
            yield path


def linked_crates():
    """The crates.io packages `veecut` links on TARGETS: normal dependencies, not build tools."""
    command = ["cargo", "metadata", "--locked", "--format-version", "1"]
    for target in TARGETS:
        command += ["--filter-platform", target]
    metadata = json.loads(subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout)
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node["deps"] for node in metadata["resolve"]["nodes"]}
    found = set()
    waiting = [key for key, package in packages.items() if package["name"] == "veecut"]
    while waiting:
        key = waiting.pop()
        if key not in found:
            found.add(key)
            waiting += [d["pkg"] for d in nodes[key] if any(k["kind"] is None for k in d["dep_kinds"])]
    linked = [packages[key] for key in found if packages[key]["source"]]
    return sorted(linked, key=lambda package: (package["name"], package["version"]))


def crate_texts(package):
    """The files with a crate's licence texts, or none when it has no licence text for itself."""
    folder = Path(package["manifest_path"]).parent
    # VeeCut takes a crate that offers the GPL under its other licence.
    files = [path for path in licence_files(folder) if "GPL" not in path.name]
    if any(path.parent == folder for path in files):
        return files
    for repository, licences, names in WITHOUT_FILES:
        # An entry with several licences has the text of one; the crate must bring the others.
        complete = files or len(licences) == 1
        if complete and repository in (None, package["repository"]) and met(package["license"], licences):
            return [ROOT / "scripts/licenses" / f"{name}.txt" for name in names] + files
    return []


def main(output):
    problems, numbers, texts = [], {}, []

    def number(path):
        """The number of a text in the last section. The same words are printed once."""
        text = path.read_text(encoding="utf-8", errors="replace").strip()
        key = " ".join(text.split())
        if key not in numbers:
            numbers[key] = len(numbers) + 1
            texts.append(text)
        return numbers[key]

    crates = []
    for package in linked_crates():
        name = f"{package['name']} {package['version']}"
        licence = package["license"] or "no licence"
        if not met(licence, ACCEPTED):
            problems.append(f"{name}: unexpected licence: {licence}")
            continue
        files = crate_texts(package)
        if not files:
            problems.append(f"{name}: no licence text ({licence}, {package['repository']})")
        shown = ", ".join(map(str, sorted({number(path) for path in files})))
        source = f"https://crates.io/crates/{package['name']}/{package['version']}"
        crates.append(f"{name}: {licence}. {source} [{shown}]")

    assets = list(licence_files(ROOT / "crates"))
    licensed = {path.parent for path in assets}
    for path in sorted((ROOT / "crates").rglob("*")):
        if path.suffix in FONTS | MODELS and path.parent not in licensed:
            problems.append(f"{path.relative_to(ROOT)}: no licence file beside it")
    built_in = [f"{path.relative_to(ROOT).as_posix()} [{number(path)}]" for path in assets]

    if problems:
        sys.exit(
            "THIRD_PARTY_NOTICES was not written:\n" + "\n".join(problems) + "\nIn this script, add a "
            "missing text to WITHOUT_FILES, or a licence to ACCEPTED once you have read it."
        )

    rustc = subprocess.run(["rustc", "--version"], check=True, stdout=subprocess.PIPE, text=True)
    apache = number(ROOT / "scripts/licenses/Apache-2.0.txt")
    parts = [
        "VeeCut Studio: third-party notices\n\n"
        "VeeCut Studio is MIT licensed; see LICENSE. It is built with the work below. Numbers in\n"
        "brackets point to the licence texts at the end.",
        "CREDITS\n\n" + (ROOT / "CREDITS.md").read_text(encoding="utf-8").strip(),
        "FONTS, MODEL, SOUNDS AND LOOKS BUILT INTO VEECUT\n\n" + "\n".join(built_in),
        "RUST CRATES\n\n"
        "The source of each version is at the address given. Some are used on one system only.\n\n"
        f"Rust standard library, {rustc.stdout.strip()}: MIT OR Apache-2.0. "
        f"https://github.com/rust-lang/rust [{apache}]\n" + "\n".join(crates),
        *(f"LICENCE TEXT {n}\n\n{text}" for n, text in enumerate(texts, 1)),
    ]
    with open(output, "w", encoding="utf-8", newline="\n") as file:
        file.write(f"\n\n{'=' * 80}\n\n".join(parts) + "\n")
    print(f"{output}: {len(crates)} crates, {len(built_in)} built-in licences, {len(texts)} texts")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
