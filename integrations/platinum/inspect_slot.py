# SPDX-License-Identifier: GPL-3.0-or-later
"""Convert an explicitly supplied copy of one K95 RGB Platinum slot to an offline draft."""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import sys

from draft import MAX_DRAFT, MAX_INPUT, check
from profile_xml import inspect_xml
from slot_files import inspect_files


FILES = r"PROFILE\.(?:DAT|I|MAP|ZIP)|M[0-9A-F]{3}|LGHTCNT\.CNT|LGHT_[0-9]{2}\.[DKR]"
DUMP = re.compile(r"slot([0-2])_(" + FILES + r")_(?:read|write)_[0-9]+\.bin", re.I | re.ASCII)


def ordinary(path, *, directory=False):
    info = path.lstat()
    check(not (getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
          and (stat.S_ISDIR if directory else stat.S_ISREG)(info.st_mode),
          "Choose a regular local copy without links.")


def read(path, limit=MAX_INPUT):
    ordinary(path)
    with path.open("rb") as file:
        raw = file.read(limit + 1)
    check(len(raw) <= limit, "Input exceeds 16 MiB.")
    return raw


def directory(path, slot, model):
    ordinary(path, directory=True)
    files = {}
    styles = set()
    for count, item in enumerate(path.iterdir(), 1):
        check(count <= 1024, "Select a folder with at most 1024 files.")
        match = DUMP.fullmatch(item.name)
        if match:
            check(slot is not None, "Specify --slot 1, 2 or 3 for a numbered dump.")
            if int(match[1]) != slot - 1:
                continue
            name = match[2].upper()
            styles.add("numbered")
        elif re.fullmatch(FILES, item.name, re.I | re.ASCII):
            name = item.name.upper()
            styles.add("plain")
        else:
            continue
        check(len(styles) == 1, "Mixed plain and numbered slot files.")
        check(name not in files, f"Duplicate slot file {name}.")
        files[name] = item
    archive = files.pop("PROFILE.ZIP", None)
    if model:
        check(archive is not None, "This slot has no PROFILE.ZIP.")
        return inspect_xml(read(archive), slot, compressed=True)
    check("PROFILE.I" in files, "No binary slot here. Use --model to read PROFILE.ZIP.")
    records = {}
    remaining = MAX_INPUT
    for name, item in files.items():
        records[name] = read(item, remaining)
        remaining -= len(records[name])
    doc = inspect_files(records, slot)
    if archive:
        doc["notes"].append("The separate PROFILE.ZIP was skipped. Preview it with --model.")
    return doc


def inspect(path, slot=None, model=False):
    check(not path.drive.startswith("\\") and ":" not in path.name,
          "Use a local copy without alternate streams.")
    if path.is_dir():
        return directory(path, slot, model)
    check(not model, "Use --model only on a slot folder.")
    suffix = path.suffix.lower()
    check(suffix in (".zip", ".cueprofiledata", ".xml"), "Choose PROFILE.ZIP, hardware XML or a slot folder.")
    return inspect_xml(read(path), slot, compressed=suffix == ".zip")


def serialize(doc):
    data = (json.dumps(doc, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
    check(len(data) <= MAX_DRAFT, "Draft exceeds the editor's 2 MiB limit.")
    return data


def save(path, data):
    reserved = os.path.isreserved(path) if hasattr(os.path, "isreserved") else path.is_reserved()
    check(path.suffix.lower() == ".json" and not path.drive.startswith("\\") and not reserved
          and ":" not in path.name, "Choose a new local .json file.")
    with path.open("xb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("copy", type=Path, help="Hardware .cueprofiledata, PROFILE.ZIP, XML or slot folder")
    parser.add_argument("--slot", type=int, choices=(1, 2, 3), help="Physical slot, required for numbered dumps")
    parser.add_argument("--model", action="store_true", help="Read the slot folder's PROFILE.ZIP only")
    parser.add_argument("--output", type=Path, help="Save a new JSON draft instead of printing a preview")
    args = parser.parse_args()
    try:
        data = serialize(inspect(args.copy, args.slot, args.model))
        if args.output:
            save(args.output, data)
            print("Draft saved. Open it in the K95 Platinum editor.")
        else:
            sys.stdout.buffer.write(data)
    except FileExistsError:
        parser.exit(1, "Choose a new file. The existing one was left alone.\n")
    except (ValueError, OSError, OverflowError) as exc:
        parser.exit(1, f"Unable to prepare the draft. {exc}\n")


if __name__ == "__main__":
    main()
