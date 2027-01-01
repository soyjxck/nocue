# SPDX-License-Identifier: GPL-3.0-or-later
"""Review firmware, recovery or wireless pairing steps offline. Never opens a device or updater."""

import argparse
import hashlib
import json
import lzma
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
import zlib

from tools import firmware_report as report


# Keep these aligned with nocue_core::firmware::supported. Only the service
# can check live descriptors, identity, mode, competing owners and reservations.
HANDOFF = frozenset("""
    1BAC 1B7A 1B79 1B9E 2B03 1B7C 1B7D 1BC5 1BFE 2B05 1BAF 1BC3 2B0D 2B0E
    1BCF 1BFD 1BFF 2B0A 2B01 1BC0 2B14 1BB3 1BC4 1BD4 1BB9
""".split())
# The published utility list names models, not USB IDs. Never use a family
# match to grant the noCUE handoff, pair a receiver or identify a package.
VENDOR_ONLY = frozenset("""
    1BC6 2B04 1B6E 2B02 1BB6 1BD3 1BB5 1BD6 1B98 2B22
    0A8F 0A97 2A0F 1B62 1BA6 1BDC 2B00 2A02 2A08
""".split())
MODELS = ("https://www.corsair.com/us/en/explorer/gamer/accessories/"
          "corsair-firmware-update-utility-everything-you-need-to-know/")
HELP = "https://help.corsair.com/hc/en-us/articles/360025278572-Updating-device-firmware"
LCD_HELP = "https://help.corsair.com/hc/en-us/articles/4418659064077"
SUPPORT = "https://help.corsair.com/hc/en-us"
HUB = "https://www.corsair.com/web-hub/index.html"
GUIDES = "https://www.corsair.com/us/en/explorer/gamer/"
RADIO = ("https://www.corsair.com/uk/en/explorer/gamer/keyboards/"
         "understanding-the-difference-between-slipstream-multipoint-and-the-new-slipstream-wireless/")
MULTIPOINT = SUPPORT + "/articles/4403252301965-iCUE-How-to-Set-up-SLIPSTREAM-Multipoint-in-iCUE"
FAQ = SUPPORT + "/articles/4403176744717-SLIPSTREAM-Multipoint-FAQ"
# Model-specific instructions only. A shared receiver PID or Bragi generation
# cannot establish a product's pairing method or Multipoint support.
RF_KEYS = {
    "2B02": GUIDES + "keyboards/k70-core-tkl-wireless/",
    "2B0F": GUIDES + "keyboards/vanguard-96-wireless/",
    "2B21": GUIDES + "keyboards/vanguard-air-99/",
}
HUB_MICE = {
    "2B2E": GUIDES + "mice/harpoon-v2-wireless/",
    "2B25": GUIDES + "mice/sabre-v2-pro-wireless-cf/",
    "2B29": GUIDES + "mice/sabre-v2-pro-wireless-mg/",
}
VANGUARD_FAQ = ("https://www.corsair.com/us/en/p/keyboards/ch-91f901e-na/"
                "vanguard-96-wireless-mechanical-gaming-keyboard-ch-91f901e-na")
SABRE_V2_FAQ = ("https://www.corsair.com/us/en/p/gaming-mouse/ch-931g000-ww/"
                "sabre-v2-pro-ultralight-wireless-gaming-mouse-ch-931g000-ww")
SABRE_V3_GUIDE = GUIDES + "mice/sabre-v3-pro-purevector-ultralight/"
# These wired models need login. The service cannot reserve and verify them
# with its session-zero readback, so this is guidance outside noCUE only.
HUB_KEYBOARDS = {
    "2B0C": GUIDES + "keyboards/galleon-100-sd/",
    "2B31": GUIDES + "keyboards/clipper-pro-mini-60/",
}
# Firmware coverage and the pairing guide have separate evidence. A receiver is its own target.
HUB_FIRMWARE = {**HUB_MICE, **HUB_KEYBOARDS, "2B0F": VANGUARD_FAQ, "2B28": SABRE_V2_FAQ,
                "2B43": SABRE_V3_GUIDE, "2B42": SABRE_V3_GUIDE}
COMMANDER = {"0C1C", "0C32", "0C1D", "0C3C", "0C3D", "0C3E"}
ELITE_LCD = {"0C33", "0C39"}
KEYBOARD_GUIDES = {
    "1B6E": "https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/NA_K57_RGB_Wireless_QSG_WEB.pdf",
    "1BB6": "https://cwsmgmt.corsair.com/documents/keyboards/K70_PRO_MINI_QSG_AB_WW.pdf",
    "1BAB": ("https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/"
             "49_002517_AC_CN_K100_RGB_AirWireless_WEB_QSG_F.pdf"),
}
# A conservative subset of Corsair's Multipoint lists with distinct cable IDs.
MULTI_KIND = {
    **dict.fromkeys(("1BAB", "1B6E", "1BB6"), "keyboard"),
    **dict.fromkeys(("1B4C", "1B5E", "1B98", "1BB5", "1BD6", "1BF2", "1BB2", "1BB8", "1BDB"), "mouse"),
    **dict.fromkeys(("0A69", "0A41", "0A43", "0A3D", "0A3F", "0A62"), "headset"),
}
BEFORE_PAIRING = [
    "Stop here if any firmware check, update or pause is unresolved. Keep cooling active.",
    "Confirm the exact model and its original receiver. Stop if the labels or vendor prompts differ.",
]
INDEPENDENT = BEFORE_PAIRING + [
    "Use a PC free of noCUE and competing tools, such as a separate PC. Have a spare input device ready.",
]
RECOVERY = {
    "running": "Keep the device connected, the PC awake and the updater open until it finishes.",
    "interrupted": "The result is uncertain. Keep power connected. Do not retry or force an update.",
    "missing": "The original device is missing. Do not plug in a replacement to finish the check.",
    "bootloader": "Normal firmware has not returned. Do not load an image or try another updater.",
    "changed": "The identity or mode changed. Do not resume a different device.",
    "skipped": "No update was attempted.",
    "finished": "The updater reported completion.",
    "retired": "The updater has ended, its tab is closed and the original device is permanently retired.",
}


class Once(argparse.Action):
    """An outcome or target supplied twice is ambiguous, even if the last one looks safe."""
    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest, None) is not None:
            raise argparse.ArgumentError(self, "supply this option only once")
        setattr(namespace, self.dest, values)


def product_id(value):
    match = re.fullmatch(r"USB\\VID_1B1C&PID_([0-9A-F]{4})(?:&REV_[0-9A-F]{4})?(?:&MI_[0-9A-F]{2})?",
                         value.upper())
    if not value.isascii() or not match:
        raise argparse.ArgumentTypeError(r"expected USB\VID_1B1C&PID_XXXX without a path or serial")
    return match.group(1)


def fwupd_version(path, pid):
    """Read a saved fwupdmgr get-devices --json result. It cannot prove current state."""
    return fwupd_device(report.read_export(path), pid)["Version"]


def fwupd_device(export, pid):
    """Require a unique, healthy runtime device in a fwupd JSON response."""
    if pid not in report.COMPONENTS:
        raise ValueError("fwupd export comparison is limited to the three reviewed wired mice")
    devices = export.get("Devices") if isinstance(export, dict) else None
    if not isinstance(devices, list) or not all(isinstance(d, dict) for d in devices):
        raise ValueError("expected a fwupd device list")
    guid = report.guid(pid)
    matches = []
    for device in devices:
        guids = device.get("Guid", [])
        if not isinstance(guids, list) or not all(isinstance(g, str) for g in guids):
            raise ValueError("invalid fwupd GUID list")
        if guid in guids:
            matches.append(device)
    if len(matches) != 1:
        raise ValueError("expected one matching wired mouse in the fwupd export")
    device = matches[0]
    for key, value in (("VendorId", "USB:0x1B1C"), ("Protocol", "com.corsair.bp")):
        # Older fwupd exports use singular strings. Reject conflicting forms.
        if ((key not in device and key + "s" not in device)
                or device.get(key, value) != value or device.get(key + "s", [value]) != [value]):
            raise ValueError("wrong or missing fwupd vendor or protocol")
    flags = device.get("Flags")
    # fwupd can serialize FWUPD_UPDATE_STATE_SUCCESS as the integer 2.
    state = device.get("UpdateState", "unknown")
    if (device.get("Plugin") != "corsair" or device.get("VersionFormat") != "triplet"
            or not isinstance(flags, list) or not all(isinstance(f, str) for f in flags)
            or "updatable" not in flags or {"is-bootloader", "needs-bootloader", "emulated"}.intersection(flags)
            or device.get("Problems") or device.get("UpdateError")
            or (state not in ("unknown", "success") and not (type(state) is int and state in (0, 2)))
            or device.get("ParentDeviceId") or device.get("ParentId")
            or set(device["Guid"]) & {report.guid(other) for other in report.COMPONENTS if other != pid}):
        raise ValueError("fwupd did not report an unambiguous wired mouse in normal mode")
    report.triplet(device.get("Version"))
    return device


def pairing(pids):
    """Point the owner to the documented controls. Never infer a peer from a dongle ID."""
    first = pids[0]
    if len(pids) == 1 and first in ("2B10", "2B11", "2B23"):
        return "pair-keyboard-guide", BEFORE_PAIRING + [
            "Have a spare input device ready. Leave the original adapter unplugged.",
            "Select 2.4 GHz and hold Fn + Delete for three seconds.",
            "Insert the adapter while Delete and the indicator flash, within 120 seconds.",
            "Look for a solid white indicator for three seconds. Test typing wirelessly.",
            GUIDES + "keyboards/k65-plus-wireless/",
        ]
    if len(pids) == 1 and first in RF_KEYS:
        indication = ("Rapid white flashes mean pairing. Look for solid white and test typing wirelessly."
                      if first == "2B02" else "Check the wireless connection by typing with the cable detached.")
        return "pair-keyboard-guide", BEFORE_PAIRING + [
            "Have a spare input device ready. Close competing tools and connect the original adapter directly.",
            "Unplug the keyboard cable and switch to 2.4 GHz.",
            f"To check a new link, run nocuectl pairing watch {first} with the service active and wait for the prompt.",
            "If it does not reconnect, hold Fn + Delete for two seconds to enter RF pairing mode.",
            indication, RF_KEYS[first],
        ]
    if len(pids) == 1 and first in HUB_MICE:
        pair = ("On the receiver card, open the three-dot menu, choose Pair and select the mouse."
                if first == "2B2E" else "In Device Setting, choose Pair for the wireless receiver.")
        return "pair-web-hub-guide", INDEPENDENT + [
            "Charge the mouse, set it to 2.4 GHz and connect its original receiver directly.",
            "In Corsair Web Hub, authorize only that receiver.", HUB, pair,
            "Follow the prompts, wait for completion and test pointer movement wirelessly. Do not reset the device.",
            HUB_MICE[first],
        ]
    kinds = [MULTI_KIND.get(pid) for pid in pids]
    if None in kinds:
        return "hold", [
            "No reviewed pairing procedure for this selection. Use the USB cable ID of each peripheral.",
            "A receiver ID cannot identify a peer. Dedicated receivers cannot be assumed to support Multipoint.",
            RADIO, SUPPORT,
        ]
    if len(kinds) != len(set(kinds)):
        return "hold", ["Multipoint supports at most one mouse, one keyboard and one headset.", MULTIPOINT]
    if len(pids) > 1:
        receiver = ("Use the headset's own receiver and put the headset in USB mode."
                    if "headset" in kinds else "Use the original receiver from the keyboard or mouse.")
        return "pair-multipoint-guide", INDEPENDENT + [
            "Confirm all models on Corsair's Multipoint list. Keep the other receivers for recovery.",
            receiver, "Connect each device by USB directly. Open iCUE 5.14 or newer.",
            "On the receiver, choose Connections > Pair. Stop if the combination is unavailable or needs firmware.",
            "Choose Start Process. Keep all devices connected and in the same modes until iCUE finishes.",
            "Choose Close, then switch each peripheral to SLIPSTREAM and test it without its cable.", MULTIPOINT, FAQ,
        ]
    if kinds == ["mouse"]:
        return "pair-icue-guide", INDEPENDENT + [
            "Set the mouse to 2.4 GHz. In iCUE, choose the mouse > Device Settings > USB Wireless Receiver Pairing > Pair.",
            "Connect the mouse by cable and its receiver directly. Choose Start Process.",
            "Wait for completion before unplugging the cable and testing the mouse.",
            SUPPORT + "/articles/360041190571-Pair-a-wireless-mouse-in-iCUE",
        ]
    if kinds == ["headset"]:
        return "pair-icue-guide", INDEPENDENT + [
            "Set the headset to wired USB mode. Connect its cable and receiver to separate rear USB ports.",
            "In iCUE, select the receiver > Connections > Pair > Start Process.",
            "Follow the prompts to completion, then test the headset wirelessly.",
            SUPPORT + "/articles/6268290956173-How-to-Pair-a-Slipstream-wireless-headset-with-its-wireless-receiver",
        ]
    return "pair-icue-guide", INDEPENDENT + [
        "In iCUE Device Settings, start USB receiver pairing for your keyboard.",
        "Stop if iCUE does not offer pairing. Follow the pairing shortcut in the keyboard manual.",
        "Wait for completion, switch to SLIPSTREAM and test typing wirelessly.", KEYBOARD_GUIDES[first],
    ]


def route(pid):
    if pid in HANDOFF:
        return "nocue-handoff", [
            "Windows can check this model in Devices. Only continue if noCUE offers Check with Corsair.",
            "Use one direct USB connection and have another input device ready. Close iCUE.",
            "Choose Pause and open Corsair. Wait for noCUE to release the device, then confirm it in the browser.",
            "Keep it connected and the PC awake. After the check or update ends, close the tab and use Verify and resume.",
        ]
    if pid in HUB_KEYBOARDS:
        step = ("Select the GALLEON 100 SD keyboard in Web Hub. In Device Settings, check for firmware updates. "
                "The Stream Deck app has a separate update procedure."
                if pid == "2B0C" else
                "Select CLIPPER PRO MINI 60 in Web Hub. Look for a firmware update for that keyboard.")
        return "web-hub-guide", [
            "Guide only. noCUE cannot reserve this keyboard. Resolve any existing firmware pause first.",
            "Use a PC free of noCUE and competing device tools. Have another input device ready.",
            "Connect just one matching keyboard directly by USB. Confirm its exact model before authorizing it.",
            step, HUB, "Keep the browser open, the PC awake and the keyboard connected until finished.",
            "If interrupted, keep power connected and contact Corsair. Do not force an update.",
            HUB_KEYBOARDS[pid], SUPPORT,
        ]
    if pid in HUB_FIRMWARE:
        if pid == "2B0F":
            check = "For VANGUARD 96 WIRELESS, confirm the exact variant with Corsair and check Device Settings in Web Hub."
        elif pid == "2B2E":
            check = "Connect the mouse by data cable. In Corsair Web Hub, authorize the mouse and check for Update Firmware."
        elif pid == "2B28":
            check = "For the SABRE v2 PRO Ultralight, check Device Settings > Firmware Update in Corsair Web Hub."
        elif pid in {"2B43", "2B42"}:
            target = "wired mouse" if pid == "2B43" else "original receiver"
            check = (f"Only for the matching SABRE v3 PRO PureVector variant, connect just the {target} by data cable. "
                     "In Web Hub, choose Add Device, confirm that target and open Device Settings > Check for Updates. "
                     "The mouse and receiver need separate checks. Finish one before connecting the other.")
        else:
            check = "In Corsair Web Hub, select the correct receiver and choose Device Setting > Check for Updates."
        return "web-hub-guide", INDEPENDENT + [
            "Read only in noCUE. It cannot reserve this wireless device or its receiver.",
            "Fully charge the mouse or keyboard. Use direct USB connections and confirm each target separately with Corsair.",
            check, HUB, "Follow only the offered steps. Keep the browser open, PC awake and devices connected until finished.",
            "If interrupted, keep power connected and contact Corsair. Do not force an update.",
            HUB_FIRMWARE[pid], SUPPORT,
        ]
    if pid in VENDOR_ONLY:
        return "vendor-list", [
            "Read only in noCUE. Corsair lists this model family. Confirm the exact variant with Corsair.",
            "noCUE cannot reserve all required interfaces or paired devices. Do not start an updater alongside noCUE.",
            "Check the vendor list and ask Corsair about an independent update and recovery procedure.", MODELS,
        ]
    if pid in COMMANDER | ELITE_LCD:
        target = "LCD pump cap" if pid in ELITE_LCD else "Commander CORE controller"
        return "read-only", [
            f"This ID identifies the {target}. Record its version separately.",
            "Keep cooling active. The Commander controller and ELITE LCD are separate firmware targets.",
            "Cooling continuity during recovery is unverified. Do not try an update on a live CPU cooler.",
            "For an LCD error, record the icon. Never reseat the pump cap while powered. Ask Corsair about recovery.", LCD_HELP,
        ]
    if pid in {"0C3F", "0C4E"}:
        return "read-only", [
            "Keep cooling active. The iCUE LINK System Hub and the LCD are separate USB devices.",
            "Record their versions separately. noCUE has no verified update or recovery procedure for either.", SUPPORT,
        ]
    return "read-only", ["No verified noCUE firmware route for this ID. Ask Corsair about this exact device.", HELP]


def recovery(pid, state, before, after):
    notes = [RECOVERY[state]]
    if state in {"finished", "skipped"} and pid in HANDOFF:
        if after and report.triplet(after) < report.triplet(before):
            notes.append("The reported version is older. Do not resume.")
        elif state == "skipped" and after and after != before:
            notes.append("The version changed unexpectedly. Do not resume.")
        else:
            if after:
                notes.append("The version is unchanged." if before == after else "The reported version increased.")
            notes.append("Only after the updater has ended, close its tab and keep the original device connected.")
            notes.append("If noCUE paused it, use Devices > Resume control > Verify and resume. "
                         "If verification fails, keep it paused and contact Corsair.")
            return "verify-in-nocue", notes
    notes.append("Leave any noCUE pause in place. Do not clear it to retry.")
    if state != "running":
        if pid in COMMANDER | ELITE_LCD:
            notes.extend(["Keep cooling active. Report the Commander CORE and ELITE LCD separately.",
                          "Never reseat the pump cap while powered. Record any error icon for Corsair.", LCD_HELP])
        elif pid in HUB_KEYBOARDS:
            notes.extend(["Record the keyboard version and last Web Hub step. Follow the model-specific guide with Corsair.",
                          HUB_KEYBOARDS[pid]])
        elif pid in HUB_FIRMWARE or pid in VENDOR_ONLY:
            notes.append("Record which target the browser selected. Receiver and peripheral versions are separate.")
        notes.extend(["Contact Corsair with the product ID, known versions and the last updater step.", HELP, SUPPORT])
    return "hold", notes


def nocue_target(item, inventory):
    pid = item.get("pid") if isinstance(item, dict) else None
    if not isinstance(pid, str) or pid not in HANDOFF or pid not in inventory:
        raise ValueError("unexpected noCUE device")
    # The USB inventory abbreviates the three wired K100 RGB variants.
    model = "K100 RGB" if pid in {"1B7C", "1B7D", "1BC5"} else inventory[pid]
    if item.get("handoffModel") != model or item.get("updateAvailable", False) is not None:
        raise ValueError("unexpected noCUE firmware target")
    report.triplet(item.get("observedVersion"))
    return pid, item["observedVersion"]


def nocue_verification(item, state, versions, inventory):
    """Keep only validated versions and the app's result. The private ID never leaves the app."""
    if (state["paused"] or not isinstance(item, dict) or "enteredVersion" not in item or "recheckVersion" not in item
            or item.get("recheck") not in ("waiting", "different-device", "different-version", "matched")):
        raise ValueError("invalid noCUE verification")
    pid, before = nocue_target(item.get("before"), inventory)
    readback, entered = item.get("readbackVersion"), item["enteredVersion"]
    baseline = report.triplet(before)
    if report.triplet(readback) < baseline or (entered is not None and report.triplet(entered) < baseline):
        raise ValueError("older version in a noCUE resume report")
    observed = item["recheckVersion"]
    if observed is not None:
        report.triplet(observed)
    if ((observed is not None) != (item["recheck"] in ("matched", "different-version"))
            or (observed == readback) != (item["recheck"] == "matched")):
        raise ValueError("inconsistent noCUE device recheck")
    mismatch = entered is not None and entered != readback
    if (state["needsAttention"] != (mismatch or item["recheck"] != "matched")
            or (state["blocked"] and item["recheck"] != "waiting")
            or (not state["needsAttention"] and versions.get(pid) != readback)):
        raise ValueError("inconsistent noCUE verification")
    return {"pid": pid, "before": before, "readback": readback, "entered": entered,
            "recheck": item["recheck"], "observed": observed}


def nocue_status(path, inventory):
    """Validate the redacted shape emitted by nocuectl firmware or devices, never the private pause file."""
    return nocue_data(report.read_export(path), inventory)


def nocue_data(data, inventory):
    """Validate the same schema for a saved report and for the read-only CLI."""
    flags = {"paused", "needsAttention", "blocked", "canReviewRemoval"}
    extra = {"serviceProblem", "browserLaunchFailed"}
    if isinstance(data, dict) and "firmwareCheck" in data:
        if (flags | extra | {"candidates", "beforePause", "verification"}) & data.keys() or not isinstance(data.get("devices"), list):
            raise ValueError("ambiguous noCUE export")
        data = data["firmwareCheck"]
    if (not isinstance(data, dict) or any(type(data.get(key)) is not bool for key in flags)
            or any(type(data.get(key, False)) is not bool for key in extra)
            or "beforePause" not in data or not isinstance(data.get("candidates"), list)):
        raise ValueError("expected a saved nocuectl firmware or devices report")
    paused, before, candidates = data["paused"], data["beforePause"], data["candidates"]
    if (paused != (before is not None) or (paused and not data["needsAttention"])
            or (data["canReviewRemoval"] and (not paused or data["blocked"]))
            or (data.get("browserLaunchFailed") and not paused)
            or (data.get("serviceProblem") and not data["needsAttention"])
            or (candidates and (paused or data["blocked"] or data["needsAttention"]))):
        raise ValueError("inconsistent noCUE firmware state")
    versions = {}
    for item in [before] if paused else candidates:
        pid, version = nocue_target(item, inventory)
        if pid in versions:
            raise ValueError("duplicate noCUE device")
        versions[pid] = version
    state = {key: data[key] for key in sorted(flags | extra) if key in data}
    if data.get("verification") is not None:
        state["verification"] = nocue_verification(data["verification"], state, versions, inventory)
    return state, versions


def review_readback(args, state, result):
    notes = ["Saved information only. A report cannot prove identity, freshness or that an update was installed."]
    check = state.get("verification")
    if not check or check["pid"] != args.pid or state["blocked"] or state.get("serviceProblem"):
        return "hold", notes + ["No matching desktop verification. Check the original device in Devices."]
    if args.recover:
        return "hold", notes + ["This report records a resume. It cannot authorize recovery of a pause."]
    if "installed" in result and result["installed"] != check["before"]:
        return "hold", notes + ["The pre-check versions differ. Check that the reports describe the same handoff."]
    result["installed"] = check["before"]
    result["readback"] = check["readback"]
    result["recheck"] = check["recheck"]
    if check["observed"] is not None:
        result["observed"] = check["observed"]
    if check["entered"] is not None:
        result["entered"] = check["entered"]
        if check["entered"] != check["readback"]:
            return "hold", notes + ["The entered version differs from the service reading. Contact Corsair before another update.", HELP]
    if check["recheck"] != "matched":
        reason = {"waiting": "The original device had not reported again.",
                  "different-device": "The USB identity changed.",
                  "different-version": "A later device reading differed from the resume version."}
        return "hold", notes + [reason[check["recheck"]], "Review Devices before another check. If unresolved, contact Corsair.", HELP]
    change = "unchanged" if check["before"] == check["readback"] else "higher"
    return "readback-report", notes + [
        f"The app recorded a matching device reading after resume. The version was {change}.",
        "Only Corsair can confirm current update availability.",
    ]


def review_export(args, inventory, result):
    state, versions = nocue_status(args.nocue, inventory)
    result["saved_status"] = state
    caution = ["Saved information only. Check the current state in Devices. Leave any unresolved pause in place.",
               "Keep the PC awake and devices connected while any update is in progress."]
    if state["blocked"]:
        return "hold", caution + ["Another program had control. Do not start a second updater."]
    if state.get("serviceProblem"):
        return "hold", caution + ["The service reported a problem. Review Devices before resuming or clearing a pause."]
    if args.after:
        if not state["paused"] or args.pid not in versions:
            return "hold", caution + ["The first report must show a pause for this USB ID."]
        result["installed"] = versions[args.pid]
        later, _ = nocue_status(args.after, inventory)
        return review_readback(args, later, result)
    if state.get("verification", {}).get("pid") == args.pid:
        return review_readback(args, state, result)
    if state["needsAttention"] and not state["paused"]:
        return "hold", caution + ["The firmware check needs attention. Review the problem in Devices."]
    if args.pid not in versions:
        return "hold", caution + ["The report has no matching target for this USB ID. Check the original device."]
    result["installed"] = versions[args.pid]
    if not state["paused"]:
        if args.recover:
            return "hold", caution + ["The report does not show a pause. A candidate cannot confirm a previous handoff."]
        return "review-in-nocue", caution + ["The model was a candidate. Only use Check with Corsair if Devices still offers it."]
    if state.get("browserLaunchFailed") and not args.recover:
        return "hold", caution + ["The app could not open Corsair. If no update started, close any updater tabs.",
                                  "Review the pause in Devices before trying again. Use --recover skipped only if no update ran."]
    if args.recover == "retired":
        if not state["canReviewRemoval"]:
            return "hold", caution + ["The service did not confirm sustained absence. Never disconnect a device to clear a pause."]
        return "review-removal", caution + [
            RECOVERY["retired"], "Never unplug a device to make it eligible. If any of this is uncertain, keep the pause.",
            "Only for permanent removal, review Clear pause in Devices. The service must verify absence again.",
        ]
    if not args.recover:
        return "hold", caution + ["The version is from before the pause. Use --recover with the actual updater outcome."]
    if state["canReviewRemoval"] and args.recover in {"finished", "skipped"}:
        return "hold", caution + ["The original device was absent. After the updater ends, check its identity in Devices."]
    action, steps = recovery(args.pid, args.recover, result["installed"], args.readback)
    return action, caution + steps


def check(args):
    pid = args.pid
    inventory = report.inventory()
    name = inventory.get(pid)
    if name is None:
        raise ValueError("unknown Corsair USB ID. Keep any pause in place and ask Corsair for help")
    result = {"usb_id": f"1B1C:{pid}", "model": name, "native_write": False}
    if args.pair is not None:
        if any(extra not in inventory for extra in args.pair):
            raise ValueError("unknown peripheral USB ID. Check each cable ID separately")
        result["additional_devices"] = [{"usb_id": f"1B1C:{p}", "model": inventory[p]} for p in args.pair]
        result["action"], result["steps"] = pairing([pid, *args.pair])
        return result
    if args.installed is not None:
        report.triplet(args.installed)
        result["installed"] = args.installed
    if args.recover:
        if args.readback is not None:
            report.triplet(args.readback)
            result["readback"] = args.readback
        result["outcome"] = args.recover
    if args.nocue:
        result["action"], result["steps"] = review_export(args, inventory, result)
        return result
    if args.recover:
        result["action"], result["steps"] = recovery(pid, args.recover, args.installed, args.readback)
        return result

    result["action"], result["steps"] = route(pid)
    if args.fwupd:
        result["installed"] = fwupd_version(args.fwupd, pid)
        result["steps"] = ["Version from a saved fwupd export. The Corsair plugin reports unsigned payloads.",
                           "A saved inventory cannot authorize an update. Ask Corsair about recovery for this revision.", HELP]
        result["action"] = "fwupd-report"
    if args.snapshot:
        catalogue = report.verify(report.read_files(args.snapshot))
        result["catalogue_sha256"] = hashlib.sha256(catalogue).hexdigest()
        records = report.releases(catalogue, {pid: name})
        if args.cab:
            cabinet = report.identify_cab(args.cab, records)
            result["cabinet_sha256"] = cabinet.archive[1]
            result["component"] = cabinet.component
            result["action"] = "cabinet-report"
            result["steps"] = ["Only the archive bytes match. No payload signature or board revision was verified.",
                               "Do not use this file to update or recover a device."]
            records = [cabinet]
        result["history"] = []
        for row in records:
            entry = {"version": row.version, "date": row.released.isoformat()}
            if "installed" in result:
                current, listed = report.triplet(result["installed"]), report.triplet(row.version)
                entry["installed_is"] = "older" if current < listed else "newer" if current > listed else "equal"
            result["history"].append(entry)
        result["steps"].append("LVFS history cannot establish current availability, device compatibility or recovery.")
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument("--pid", action=Once, type=str.upper, help="four-digit Corsair USB product ID")
    target.add_argument("--hardware-id", action=Once, type=product_id, dest="pid", help="Windows USB hardware ID without a serial")
    before = parser.add_mutually_exclusive_group()
    before.add_argument("--installed", action=Once, metavar="VERSION", help="current version or version before the handoff")
    before.add_argument("--fwupd", action=Once, type=Path, help="saved fwupdmgr get-devices JSON, for reviewed wired mice")
    before.add_argument("--nocue", action=Once, type=Path, help="review a saved desktop or nocuectl firmware report")
    parser.add_argument("--after", action=Once, type=Path, help="compare a paused --nocue report with the app report after resume")
    parser.add_argument("--pair", action=Once, nargs="*", type=str.upper, metavar="PID",
                        help="show pairing steps for the peripheral, plus up to two more cable IDs for Multipoint")
    parser.add_argument("--snapshot", action=Once, type=Path, help="local signed LVFS catalogue folder")
    parser.add_argument("--cab", action=Once, type=Path, help="compare one local cabinet against --snapshot")
    parser.add_argument("--recover", action=Once, choices=RECOVERY, help="what happened during the vendor handoff")
    parser.add_argument("--readback", action=Once, metavar="VERSION", help="reported version after a completed or skipped check")
    parser.add_argument("--json", action="store_true", help="output a shareable JSON report")
    args = parser.parse_args(argv)
    if args.pair is not None and (len(args.pair) > 2 or args.installed is not None or args.fwupd or args.nocue
                                  or args.snapshot or args.cab or args.recover or args.readback is not None):
        parser.error("--pair takes up to two additional peripheral IDs and no firmware options")
    if args.nocue and args.snapshot:
        parser.error("review the saved noCUE state separately from catalogue files")
    if args.after and (not args.nocue or args.recover or args.readback is not None):
        parser.error("--after requires --nocue and uses the app's recorded result instead of --recover or --readback")
    if args.recover == "retired" and not args.nocue:
        parser.error("--recover retired requires a saved --nocue status and permanent removal after the updater ended")
    if args.cab and (not args.snapshot or args.pid not in report.COMPONENTS):
        parser.error("--cab requires --snapshot and a reviewed wired mouse ID (1BAC, 1B7A or 1B79)")
    if args.recover and (args.snapshot or args.fwupd):
        parser.error("recovery uses the handoff outcome, independent of catalogues and fwupd")
    if args.readback is not None and (args.recover not in {"finished", "skipped"} or not (args.installed or args.nocue)):
        parser.error("--readback requires --installed or --nocue and --recover finished or skipped")
    try:
        result = check(args)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError, RecursionError,
            ET.ParseError, lzma.LZMAError, zlib.error, subprocess.TimeoutExpired) as error:
        print(f"Firmware check unavailable. {error}", file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps(result, indent=2))
    else:
        print(result["usb_id"], result["model"])
        if args.pair is not None:
            for device in result["additional_devices"]:
                print(device["usb_id"], device["model"])
            print("Pairing guide only. noCUE cannot create pairings or reserve a receiver.")
        else:
            print("Device firmware only. No native writes. Settings > Updates is for the noCUE app.")
        print("Action", result["action"])
        installed = "Before pause" if args.recover or "recheck" in result or result.get("saved_status", {}).get("paused") else "Installed"
        for key, label in (("installed", installed), ("readback", "Readback"), ("entered", "Entered version"),
                           ("recheck", "Device recheck"), ("observed", "Later device version"), ("component", "LVFS component"),
                           ("catalogue_sha256", "Verified catalogue SHA-256"), ("cabinet_sha256", "Cabinet SHA-256")):
            if key in result:
                print(label, result[key])
        if result.get("history") == []:
            print("No matching LVFS record. Update status is unknown.")
        for entry in result.get("history", []):
            relation = f"  Installed version is {entry['installed_is']}." if "installed_is" in entry else ""
            print("LVFS", entry["date"], entry["version"] + relation)
        for step in result["steps"]:
            print(step)
    return 3 if result["action"] == "hold" else 0


if __name__ == "__main__":
    sys.exit(main())
