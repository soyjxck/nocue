#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Collect the licences of the Rust libraries in the Linux programs and the embedded font."""
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
LICENSE = re.compile(r"^(?:(?:un)?licen[cs]e|copying|copyright|notice)(?:[._-]|$)", re.I)


def dependencies(packages, tree):
    by_name = {f"{p['name']} v{p['version']}": p for p in packages}
    names = {line.partition(" (")[0].strip() for line in tree.splitlines() if line.strip()}
    return [by_name[name] for name in sorted(names) if by_name[name]["source"]]


def linked(programs):
    def output(*args):
        return subprocess.check_output(args, cwd=ROOT, encoding="utf-8")

    target = next(line[6:] for line in output("rustc", "-vV").splitlines() if line.startswith("host: "))
    metadata = output("cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target)
    tree = output("cargo", "tree", "--locked", *programs, "--target", target,
                  "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}")
    return dependencies(json.loads(metadata)["packages"], tree)


def license_files(package):
    folder = Path(package["manifest_path"]).parent
    files = {folder / package["license_file"]} if package.get("license_file") else set()
    base = folder
    if package["source"].startswith("git+"):
        # The GPUI workspace carries its additional shader notice at the checkout root.
        base = next((p for p in (folder, *folder.parents) if (p / ".git").exists()), None)
        if base is None:
            raise ValueError(f"Could not locate the checkout for {folder}")
    for directory in {base, folder}:
        for entry in directory.iterdir():
            if entry.is_file() and LICENSE.match(entry.name):
                files.add(entry)
            elif entry.is_dir() and entry.name.lower() == "licenses":
                files.update(p for p in entry.iterdir() if p.is_file())
    return base.resolve(), sorted(files)


def read_text(path, base):
    # Git can leave a symlink as a file containing only its relative target.
    for _ in range(8):
        path = path.resolve()
        if not path.is_relative_to(base):
            raise ValueError(f"Licence link leaves {base}: {path}")
        if not path.is_file():
            break
        text = path.read_text(encoding="utf-8-sig").strip()
        if not text:
            break
        if "\n" in text or not LICENSE.match(Path(text).name):
            return text
        path = path.parent / text
    raise ValueError(f"Empty or unresolved licence: {path}")


def bundle(packages, root=ROOT):
    texts = {}

    def add(name, text):
        key = " ".join(text.split())
        _, names = texts.setdefault(key, (text, {}))
        names[name] = None

    missing = []
    for package in packages:
        license_id = package["license"] or "see licence file"
        name = f"{package['name']} {package['version']} ({license_id})"
        base, files = license_files(package)
        if not files:
            supplied = root / "installer/licenses" / (package["name"] + ".txt")
            if supplied.is_file():
                base = supplied.parent.resolve()
                files.append(supplied)
            else:
                missing.append((name, license_id))
        for file in files:
            add(name, read_text(file, base))

    # Only reuse complete standard texts whose terms do not vary with the copyright holder.
    standards = {"Apache-2.0": "Apache License Version 2.0", "BSL-1.0": "Boost Software License"}
    unresolved = []
    for name, license_id in missing:
        choices = license_id.replace("(", "").replace(")", "").split(" OR ")
        standard = next((text for kind, start in standards.items() if kind in choices and " AND " not in license_id
                         for key, (text, _) in texts.items() if key.startswith(start)), None)
        if standard:
            add(name, standard)
        else:
            unresolved.append(name)
    if unresolved:
        raise ValueError("Missing licence texts. Check installer/licenses for " + ", ".join(unresolved))
    add("Host Grotesk (subset, OFL-1.1)", read_text(root / "crates/app/ui/fonts/OFL-HostGrotesk.txt", root.resolve()))
    rule = "-" * 80
    parts = ["noCUE for Linux includes the following libraries and font."]
    for text, names in texts.values():
        parts.append(f"{rule}\n" + "\n".join(names) + f"\n{rule}\n\n{text}")
    report = "\n\n".join(parts) + "\n"
    if any(p["name"] == "gpui" for p in packages) and not all(credit in report for credit in ("Zed Industries", "Mohammad Amara")):
        raise ValueError("Missing GPUI or rust-glass notice. Check the GPUI checkout.")
    return report


if __name__ == "__main__":
    output_path = Path(sys.argv[1])
    included = linked(sys.argv[2:])
    output_path.write_text(bundle(included), encoding="utf-8")
    print(f"{len(included)} libraries and Host Grotesk in {output_path}")
