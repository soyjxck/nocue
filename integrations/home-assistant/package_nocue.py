# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a standalone Home Assistant archive using only known package files."""

import argparse
from io import BytesIO
import json
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

HERE = Path(__file__).resolve().parent
COMPONENT = HERE / "custom_components" / "nocue"
FILES = (
    "__init__.py", "api.py", "binary_sensor.py", "button.py", "config_flow.py",
    "const.py", "coordinator.py", "entity.py", "manifest.json", "model.py",
    "number.py", "scene.py", "select.py", "sensor.py", "strings.json", "switch.py",
    "translations/en.json",
)


def build_archive() -> bytes:
    files = {name: COMPONENT / name for name in FILES}
    license_path = HERE.parents[1] / "LICENSE"
    files["LICENSE"] = license_path if license_path.is_file() else license_path.with_suffix(".txt")
    files["README.md"] = HERE / "README.md"
    result = BytesIO()
    with ZipFile(result, "w") as archive:
        for name, source in sorted(files.items()):
            info = ZipInfo(f"custom_components/nocue/{name}")
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, source.read_bytes(), compress_type=ZIP_DEFLATED)
    return result.getvalue()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output_directory", type=Path)
    output = parser.parse_args().output_directory
    version = json.loads((COMPONENT / "manifest.json").read_text(encoding="utf-8"))["version"]
    if len(version.split(".")) != 3 or not all(part.isdecimal() for part in version.split(".")):
        parser.error("Expected a three-part numeric component version")
    archive = build_archive()
    output.mkdir(parents=True, exist_ok=True)
    path = output / f"noCUE-home-assistant-{version}.zip"
    path.write_bytes(archive)
    print(path)


if __name__ == "__main__":
    main()
