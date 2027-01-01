# SPDX-License-Identifier: GPL-3.0-or-later
"""Mirror noCUE lights and scenes to selected LAN lights and local OpenRGB controllers."""

import argparse
from contextlib import closing
from dataclasses import asdict, dataclass
from http.client import HTTPException
import json
from pathlib import Path
import sys
import time

import lan
import pc_rgb
from settings import (Access, Device, Error, Target, address, devices, key_path, load_access,
                      read_file, require, save_access, target)

POLL_SECONDS = 2
MAX_ATTEMPTS = 3
FAILURES = (Error, OSError, HTTPException, EOFError, ValueError)


def report(where, exc):
    # Network exceptions can contain headers, paths or payloads with tokens.
    detail = str(exc) if isinstance(exc, Error) else "Operation failed. Check the connection and settings."
    print(f"{where}: {detail}", file=sys.stderr)


@dataclass
class Mirror:
    device: Device
    key: Access | None
    wanted: Target | None = None
    attempts: int = 0
    sent: bool = False

    def update(self, state, hue_ready, pc):
        desired = target(self.device, state)
        if self.wanted != desired:
            self.wanted, self.attempts, self.sent = desired, 0, False
        if self.sent or self.attempts >= MAX_ATTEMPTS:
            return self.sent

        self.attempts += 1
        ip = self.device.ip
        if self.device.kind == "hue":
            # Space grouped commands when several rooms share a bridge.
            time.sleep(max(0, hue_ready.get(ip, 0) - time.monotonic()))
        try:
            if self.device.controller:
                pc.apply(self.device.controller, desired)
            else:
                lan.apply(self.device, self.key, desired)
            self.sent = True
        except FAILURES as exc:
            where = self.device.controller.name if self.device.controller else ip
            report(f"{self.device.kind} {where}, attempt {self.attempts}", exc)
        finally:
            if self.device.kind == "hue":
                hue_ready[ip] = time.monotonic() + 1
        return self.sent


def preview(device, state):
    desired = target(device, state)
    info = {"type": device.kind, "brightness": desired.brightness}
    if device.controller:
        info.update(asdict(device.controller))
        info["output"] = "#" + pc_rgb.scaled(desired).hex().upper()
    else:
        info["ip"] = device.ip
    if device.group:
        info["group"] = device.group
    if desired.look:
        if desired.look.scene:
            info["scene"] = desired.look.scene
        else:
            info["colour"] = "#" + bytes(desired.look.rgb).hex().upper()
    return info


def run(config, once):
    mirrors = [Mirror(d, load_access(d.kind, d.ip)) for d in config]
    if not once:
        print("Following noCUE. Press Ctrl+C to stop.", flush=True)
    failures = 0
    while True:
        try:
            state = lan.read_nocue()
        except FAILURES as exc:
            report("noCUE (check Dashboard and API)", exc)
            failures += 1
            if once or failures >= MAX_ATTEMPTS:
                return 1
        else:
            failures = 0
            hue_ready = {}
            # Try every output even if one failed. Retry only on fresh snapshots.
            with closing(pc_rgb.Client()) as pc:
                sent = [mirror.update(state, hue_ready, pc) for mirror in mirrors]
            if once:
                return 0 if all(sent) else 1
        time.sleep(POLL_SECONDS)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for command, help_text in (("pair", "Save one device key in your local profile."),
                               ("list", "List Hue groups and scenes, Nanoleaf effects or OpenRGB controllers.")):
        sub = commands.add_parser(command, help=help_text)
        if command == "list":
            sub.add_argument("kind", choices=("hue", "nanoleaf", "openrgb"))
            sub.add_argument("ip", nargs="?", help="Required for Hue and Nanoleaf. Omit for OpenRGB.")
        else:
            sub.add_argument("kind", choices=("hue", "nanoleaf"))
            sub.add_argument("ip")
    for command, help_text in (("check", "Check the configuration offline."),
                               ("preview", "Read noCUE and show targets without contacting lights."),
                               ("run", "Send changes to the configured lights. Stop with Ctrl+C.")):
        sub = commands.add_parser(command, help=help_text)
        sub.add_argument("config", type=Path)
        if command == "run":
            sub.add_argument("--once", action="store_true", help="Send one update without retries.")

    args = parser.parse_args(argv)
    try:
        if args.command == "pair":
            ip = address(args.ip)
            path = key_path(args.kind, ip)
            require(not path.exists(), "Already paired. See the README to replace a key.")
            save_access(path, lan.pair(args.kind, ip))
            print(f"Saved pairing in {path}")
        elif args.command == "list" and args.kind == "openrgb":
            require(args.ip is None, "OpenRGB uses the local SDK server. Omit the address.")
            print(json.dumps(pc_rgb.catalogue(), indent=2))
        elif args.command == "list":
            ip = address(args.ip)
            print(json.dumps(lan.catalogue(args.kind, ip, load_access(args.kind, ip)), indent=2))
        else:
            config = devices(read_file(args.config, 65536))
            if args.command == "check":
                print(f"Configuration valid for {len(config)} device(s).")
            elif args.command == "preview":
                state = lan.read_nocue()
                print(json.dumps({"active": sorted(state.active),
                                  "targets": [preview(d, state) for d in config]}, indent=2))
            else:
                return run(config, args.once)
    except FAILURES as exc:
        report(args.command, exc)
        return 1
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
