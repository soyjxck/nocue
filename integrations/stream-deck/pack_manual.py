# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a portable noCUE Stream Deck folder ZIP, or compare one with this checkout."""

import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
import stat
from zipfile import ZipFile, ZipInfo

UUID = "io.github.soyjxck.nocue"
FOLDER = UUID + ".sdPlugin"
PLUGIN = Path(__file__).resolve().parent / FOLDER
ACTIONS = ("sensor", "scene", "profile", "lighting")
FILES = (
    "LICENSE", "manifest.json", "api.mjs", "deck.mjs", "keys.mjs", "plugin.mjs",
    "ui/inspector.html", "ui/inspector.js", "ui/inspector.css",
    "images/category.svg", "images/plugin.png", "images/plugin@2x.png",
    *(f"images/{key}{suffix}.svg" for key in ACTIONS for suffix in ("", "-key")),
)

INSTALL = rf"""noCUE for Stream Deck · Windows · manual preview

This ZIP contains a plugin folder for manual setup. Elgato's packer did not
create it. Do not rename the ZIP or open it as a .streamDeckPlugin installer.

1. Use Stream Deck 7.1 or newer and noCUE 0.2.2 or newer on the same PC.
   Extract this ZIP to a temporary folder. Only use files you trust.
2. Back up your Stream Deck profiles. Quit Stream Deck from the system tray.
3. Open %APPDATA%\Elgato\StreamDeck\Plugins in File Explorer. If the folder
   below already exists, move the existing copy outside Plugins for rollback.
   Copy this single folder directly into Plugins, including its contents.

   {FOLDER}

   Check that {FOLDER}\manifest.json is directly
   inside the copied folder. Start Stream Deck. If noCUE is missing, quit
   Stream Deck, remove the new folder and restore your previous copy.
4. In noCUE, turn on Settings > Local connections > Dashboard and API.
   Keep noCUE in the tray. Enable this again after reopening the app.
   Other local apps and users can read and change settings without a
   password while this is on. Use a trusted PC. Do not forward the port.
5. Drag noCUE > Sensor to an ordinary key and select a reading. Pressing
   a Sensor key refreshes it. Scene, Cooling Profile and Lighting keys
   change settings when pressed. Pressing a key offline queues nothing.

For removal use the Plugins tab in Stream Deck preferences. End the
connection by turning off Dashboard and API or quitting noCUE.
"""


def required_file(name: str) -> bytes:
    path = PLUGIN / name
    for node in (PLUGIN, path.parent, path):
        info = node.lstat()
        if stat.S_ISLNK(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise ValueError(f"Expected a local plugin file or directory at {node.name}")
    if not path.is_file() or not 0 < info.st_size <= 1_048_576:
        raise ValueError(f"Missing, empty or oversized plugin file {name}")
    return path.read_bytes()


def validate(files: dict[str, bytes]) -> str:
    data = json.loads(files["manifest.json"])
    if data["UUID"] != UUID or data["CodePath"] != "plugin.mjs" or data["PropertyInspectorPath"] != "ui/inspector.html":
        raise ValueError("Check the plugin folder, UUID and entry points")
    if data["Icon"] != "images/plugin" or data["CategoryIcon"] != "images/category":
        raise ValueError("Unexpected plugin icon paths")
    if data["SDKVersion"] != 2 or data["Nodejs"]["Version"] != "24" or data["Software"]["MinimumVersion"] != "7.1":
        raise ValueError("Review the runtime requirements and manual instructions")
    version = data["Version"]
    if not re.fullmatch(r"[0-9]{1,5}(?:\.[0-9]{1,5}){3}", version):
        raise ValueError("Expected a four-part numeric plugin version")
    for key, action in zip(ACTIONS, data["Actions"], strict=True):
        if (action["UUID"] != f"{UUID}.{key}" or action["Icon"] != f"images/{key}"
                or action["States"][0]["Image"] != f"images/{key}-key"):
            raise ValueError(f"Check action and image paths for {key}")
    return version


def bundle() -> tuple[str, bytes]:
    # Never glob the source tree. Keep build outputs, tests, user files and
    # development metadata out of the runtime folder.
    files = {name: required_file(name) for name in FILES}
    version = validate(files)
    entries = {f"{FOLDER}/{name}": data for name, data in files.items()}
    entries["INSTALL.txt"] = INSTALL.replace("\n", "\r\n").encode("utf-8-sig")
    output = BytesIO()
    with ZipFile(output, "w") as archive:
        for name, data in sorted(entries.items()):
            # ZIP_STORED avoids different deflate streams across zlib versions.
            info = ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, data)
    return f"noCUE-stream-deck-{version}-manual.zip", output.getvalue()


def verify(path: Path, expected: bytes) -> None:
    if path.stat().st_size != len(expected) or path.read_bytes() != expected:
        raise ValueError(f"{path} differs from the manual ZIP built from this source")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    output = parser.add_mutually_exclusive_group(required=True)
    output.add_argument("--output", type=Path, help="directory for the manual ZIP")
    output.add_argument("--verify", type=Path, help="existing manual ZIP to check without extracting it")
    args = parser.parse_args()
    try:
        name, data = bundle()
        path = args.verify
        if args.output:
            args.output.mkdir(parents=True, exist_ok=True)
            path = args.output / name
            try:
                with path.open("xb") as dest:
                    dest.write(data)
            except FileExistsError:
                # Re-running a build is fine. Never replace an unrelated file.
                pass
        verify(path, data)
    except (OSError, ValueError, KeyError, IndexError, TypeError) as error:
        parser.error(str(error))
    print(f"{sha256(data).hexdigest()}  {path}")


if __name__ == "__main__":
    main()
