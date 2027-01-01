// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// Keep the local page usable on file:// without a build, network or service.
// Cable IDs and procedures follow crates/core/src/pairing.rs. Receiver families
// come from crates/known/devices.csv and crates/peripheral/src/receiver.rs.
const Pairing = (() => {
    const help = "https://help.corsair.com/hc/en-us/articles/";
    const manuals = "https://www.corsair.com/us/en/explorer/gamer/";
    const pdf = "https://assets.corsair.com/image/upload/corsairmedia/sys_master/productcontent/";
    const headset = help + "6268290956173-How-to-Pair-a-Slipstream-wireless-headset-with-its-wireless-receiver";
    const mouse = help + "360041190571-Pair-a-wireless-mouse-in-iCUE";
    const multipoint = help + "4403252301965-iCUE-How-to-Set-up-SLIPSTREAM-Multipoint-in-iCUE";
    const faq = help + "4403176744717-SLIPSTREAM-Multipoint-FAQ";
    // A few printed names differ from the inventory's driver names.
    const labels = {
        "2B21": "VANGUARD AIR 99 WIRELESS",
        "2B43": "SABRE v3 PRO PureVector ULTRALIGHT",
        "0A54": "VOID RGB ELITE WIRELESS"
    };
    const models = new Map();
    const receivers = new Map();
    const firstGen = "1BA6 1BDC 2B00";
    const secondGen = "2B1B";
    const shared = new Set(("1B6E 1BB6 1BAB 1B4C 1B5E 1B98 1BB5 1BD6 1BF2 1BB2 1BB8 1BDB " +
        "0A69 0A41 0A43 0A3D 0A3F 0A62").split(" "));
    const watched = ["2B02", "2B0F", "2B21"];
    for (const pid of firstGen.split(" ")) receivers.set(pid, "SLIPSTREAM · first generation");
    receivers.set(secondGen, "SLIPSTREAM V2");

    function add(kind, ids, name, adapters, guide, bluetooth = "") {
        const allowed = adapters.split(" ");
        for (const pid of allowed) {
            if (!receivers.has(pid)) receivers.set(pid, name.replace(" on its charging cable", ""));
        }
        const folder = kind === "mouse" ? "mice" : "keyboards";
        const url = guide.startsWith("https://") ? guide : manuals + folder + "/" + guide + "/";
        for (const pid of ids.split(" ")) {
            models.set(pid, {pid, name, label: labels[pid] || name, kind, allowed, url, bluetooth, multipoint: shared.has(pid)});
        }
    }

    add("keyboard", "1B6E", "K57 RGB WIRELESS", "1B62", pdf + "NA_K57_RGB_Wireless_QSG_WEB.pdf",
        "Turn on the keyboard and hold Fn + F6 until the light blinks blue.");
    add("keyboard", "1BB6", "K70 PRO MINI WIRELESS", firstGen, help + "8166747984269-K70-PRO-MINI-WIRELESS-Keyboard-shortcut-guide",
        "Hold Fn with T, Y or G to pair host 1, 2 or 3.");
    add("keyboard", "1BAB", "K100 AIR WIRELESS", firstGen, pdf + "49_002517_AC_CN_K100_RGB_AirWireless_WEB_QSG_F.pdf",
        "Hold Fn and the Bluetooth key for host 1, 2 or 3 until it flashes.");
    add("keyboard", "2B02", "K70 CORE TKL WIRELESS", firstGen, "k70-core-tkl-wireless",
        "Switch to Bluetooth. To change slots, hold Fn and BLE1, BLE2 or BLE3 for two seconds.");
    add("keyboard", "2B0F", "VANGUARD 96 WIRELESS", secondGen, "vanguard-96-wireless",
        "Switch to Bluetooth. Hold Fn with numpad minus, plus or Enter for two seconds for host 1, 2 or 3.");
    add("keyboard", "2B21", "VANGUARD 99 AIR", secondGen, "vanguard-air-99",
        "Unplug the keyboard and switch to Bluetooth. Hold Fn with Home, PgUp or PgDn for two seconds for host 1, 2 or 3.");
    add("keyboard", "2B10 2B11 2B23", "K65 PLUS WIRELESS", "2B07", "k65-plus-wireless",
        "Switch to Bluetooth. To change slots, hold Fn and BLE1, BLE2 or BLE3 for three seconds.");
    add("keyboard", "2B04", "MAKR 75", firstGen, "makr-75",
        "Check the wireless module is fitted. Press Bluetooth to choose a slot, then hold Bluetooth to pair.");

    const hold = button => "Hold " + button + " while switching the mouse from off to Bluetooth.";
    const sabre = "Switch to Bluetooth. To change hosts, hold the DPI/Bluetooth button for three seconds until blue flashes.";
    const m75 = "In Bluetooth mode, hold Power until the lights go out. Hold DPI and Power together until blue flashes.";
    add("mouse", "1B4C", "IRONCLAW RGB WIRELESS", "1B66", "ironclaw-rgb-wireless", hold("Profile Up"));
    add("mouse", "1B5E", "HARPOON RGB WIRELESS", "1B65", "harpoon-rgb-wireless", hold("DPI Cycle"));
    add("mouse", "1B98", "SABRE RGB PRO WIRELESS", firstGen,
        pdf + "49_002419_CN_AA_Sabre_RGB_Pro_Wireless_ChampionSeries_QSG.pdf", hold("DPI Cycle"));
    add("mouse", "1BB5 1BD6", "M65 RGB ULTRA WIRELESS", firstGen, "m65-rgb-ultra-wireless", hold("DPI Up"));
    add("mouse", "1BF2", "M75 AIR WIRELESS", firstGen, "m75-air-wireless",
        "In Bluetooth mode, hold Power until the lights go out. Hold the scroll wheel and Power until blue flashes.");
    add("mouse", "1BB2", "DARKSTAR RGB WIRELESS", firstGen, "darkstar-wireless", hold("DPI Up"));
    add("mouse", "1BB8", "NIGHTSABRE WIRELESS", firstGen, "nightsabre-wireless", hold("DPI Up"));
    add("mouse", "1BDB", "SCIMITAR RGB ELITE WIRELESS", firstGen, "scimitar-elite-wireless", hold("DPI Toggle"));
    add("mouse", "2B2E", "HARPOON V2 WIRELESS", firstGen, "harpoon-v2-wireless",
        "Switch to Bluetooth. To change hosts, unplug the cable, switch off, hold DPI, switch to Bluetooth and release DPI.");
    add("mouse", "2B25", "SABRE V2 PRO CF", "2B35", "sabre-v2-pro-wireless-cf", sabre);
    add("mouse", "2B29", "SABRE V2 PRO MG", "2B34", "sabre-v2-pro-wireless-mg", sabre);
    add("mouse", "2B43", "SABRE V3 PRO", "2B42", "sabre-v3-pro-purevector-ultralight");
    add("mouse", "1B80", "DARK CORE RGB PRO", "1B81", "dark-core-rgb-pro", hold("Profile Cycle"));
    add("mouse", "1B7E", "DARK CORE RGB PRO SE", "1B7F", "dark-core-rgb-pro-se", hold("Profile Cycle"));
    add("mouse", "1BF1 2B08", "M75 WIRELESS", firstGen, "m75-wireless", m75);
    add("mouse", "2B32", "IRONCLAW WIRELESS SE", firstGen, "ironclaw-wireless-se", hold("Profile Up"));
    add("mouse", "2B22", "SCIMITAR ELITE WIRELESS SE", firstGen, "scimitar-elite-wireless-se", hold("DPI Toggle"));

    add("headset", "0A69", "HS80 RGB WIRELESS", "0A6A 0A6B 0A73", headset);
    add("headset", "0A41 0A43", "VIRTUOSO RGB WIRELESS", "0A42 0A44", headset);
    add("headset", "0A3D 0A3F", "VIRTUOSO RGB WIRELESS SE", "0A3E 0A40", headset);
    add("headset", "0A62", "VIRTUOSO RGB WIRELESS XT", "0A64", pdf + "CN_VIRTUOSO_RGB_Wireless_XT_QSG_AC.pdf",
        "Hold the multifunction button for 3 to 5 seconds to turn Bluetooth on. Hold again until red and blue alternate.");
    add("headset", "0A54", "VOID ELITE WIRELESS on its charging cable", "0A51 0A55 0A75",
        help + "360025279392-How-to-Pair-the-VOID-RGB-PRO-VOID-RGB-ELITE-Wireless-Headset-and-Wireless-Receiver-Dongle");

    // Other wireless USB receivers in the inventory can be identified, but
    // they cannot become candidates for any guide via a similar product name.
    const lookupOnly = new Set();
    for (const [name, ids] of [
        ["DARK CORE RGB", "1B64"], ["DARK CORE RGB SE", "1B51"], ["K63 WIRELESS", "1B50 1B8F"],
        ["KATAR PRO WIRELESS", "1B94"], ["SABRE V2 PRO", "2B2A"], ["HS35 v3 WIRELESS", "2A13"],
        ["HS55 WIRELESS", "0A8F"], ["HS70 WIRELESS", "0A38"], ["HS70 PRO WIRELESS", "0A4F"],
        ["HS80 MAX WIRELESS", "0A97 2A0F"], ["HS80 MAX WIRELESS (Xbox)", "2A0C"],
        ["HS80 MAX V2 WIRELESS", "2A1A"], ["VIRTUOSO MAX WIRELESS", "2A02"],
        ["VIRTUOSO MAX WIRELESS (Xbox)", "2A03"], ["VOID PRO WIRELESS", "0A14 0A16 0A1A"],
        ["VOID WIRELESS", "0A0C 0A2B 1B23 1B25 1B27"], ["VOID WIRELESS V2", "2A08"],
        ["VOID MAX WIRELESS V2", "2A12"], ["VOID MAX WIRELESS V2 (Xbox)", "2A05"]
    ]) {
        for (const pid of ids.split(" ")) {
            receivers.set(pid, name);
            lookupOnly.add(pid);
        }
    }

    // Accept a hardware ID, never a device instance path or a suffix with a serial.
    function product(input) {
        if (typeof input !== "string") return null;
        const value = input.trim();
        const match = /^(?:1B1C:)?([0-9a-f]{4})$/i.exec(value)
            || /^(?:USB|HID)\\VID_1B1C&PID_([0-9a-f]{4})(?:&REV_[0-9a-f]{4})?(?:&MI_[0-9a-f]{2})?(?:&COL[0-9a-f]{2})?$/i.exec(value);
        return match ? match[1].toUpperCase() : null;
    }

    function identify(input) {
        const pid = product(input);
        if (models.has(pid)) return pid + " · " + models.get(pid).label;
        if (receivers.has(pid)) return pid + " · " + receivers.get(pid) + " receiver" + (lookupOnly.has(pid) ? " · ID only" : "");
        return pid ? pid + " · Outside this guide" : "Use four hex digits or a Corsair hardware ID without a serial.";
    }

    // A family match is a filter only. Even a dedicated PID cannot prove ownership.
    function plan({mode, cables, receiver, original, blocked}) {
        const stop = (reason, candidates = []) => ({route: "hold", reason, candidates, steps: [], links: []});
        if (blocked) return stop("Resolve the reported problem before pairing. Keep cooling active and leave devices connected during an update.");
        if (!["receiver", "bluetooth", "multipoint"].includes(mode) || !Array.isArray(cables)
            || (mode === "multipoint" ? cables.length < 2 || cables.length > 3 : cables.length !== 1)) {
            return stop("Use one cable ID, or choose Multipoint for two or three devices.");
        }
        if (mode !== "bluetooth" && receiver && !cables[0]) return stop("Check the cable ID on the device itself. A receiver alone cannot identify its peers.");
        const ids = cables.map(product);
        if (ids.some(pid => receivers.has(pid))) return stop("A receiver ID is in a device field. Check the device on its cable.");
        if (ids.some(pid => !models.has(pid))) return stop("Check each cable ID against the list. A similar model name is not enough.");
        const group = ids.map(pid => models.get(pid));
        const [device] = group;
        if (mode === "bluetooth") {
            if (!device.bluetooth) return stop("No reviewed Bluetooth steps for this ID. Check the exact variant with Corsair.");
            return guide("bluetooth", "Pair in Windows", [
                "Choose an unused Bluetooth slot if possible. Pairing can replace an existing link.",
                "In Windows Settings, open Bluetooth & devices. Choose Add device, then Bluetooth.",
                device.bluetooth,
                "Choose the matching device and check any code Windows shows. Cancel if unsure. Test the connection."
            ], [["Model guide", device.url]]);
        }
        if (mode === "multipoint") {
            if (!group.every(m => m.multipoint)) return stop("This group is outside the reviewed Multipoint list. Keep the original receivers separate.");
            if (new Set(group.map(m => m.kind)).size !== group.length) return stop("Multipoint allows just one keyboard, one mouse and one headset.");
        }
        const audio = group.find(m => m.kind === "headset");
        const candidates = [...new Set(audio ? audio.allowed : group.flatMap(m => m.allowed))];
        const adapter = product(receiver);
        if (models.has(adapter)) return stop("That is a peripheral ID. Check the receiver’s own USB ID.", candidates);
        if (lookupOnly.has(adapter)) return stop("This receiver is listed for identification only. Check the exact variant with Corsair.", candidates);
        if (!candidates.includes(adapter)) {
            return stop(audio ? "Check the headset’s own receiver ID. Other receivers cannot be used for this group."
                : "Check the original receiver ID. Only the listed receiver families have a guide here.", candidates);
        }
        if (original !== true) return stop("Confirm this is the original receiver. For a replacement or an uncertain match, ask Corsair.", candidates);
        const result = mode === "multipoint" ? multiGuide(audio) : receiverGuide(device);
        return {...result, candidates};
    }

    function guide(route, title, steps, links) {
        return {route, title, steps, links, candidates: []};
    }

    function multiGuide(audio) {
        return guide("multipoint", "Share one receiver in iCUE", [
            "Check Corsair’s Multipoint list. Keep the extra receivers for recovery.",
            audio ? "Use the headset’s own receiver and set the headset to wired USB mode."
                : "Use the original receiver from the keyboard or mouse.",
            "In iCUE 5.14 or newer, select the receiver and choose Connections → Pair. Connect each device directly by USB.",
            "Stop if pairing is unavailable or firmware is required. Choose Start Process and keep everything connected until it finishes.",
            "Choose Close. Switch each device to SLIPSTREAM and test all of them without cables."
        ], [["Multipoint setup", multipoint], ["Multipoint FAQ", faq]]);
    }

    function receiverGuide({pid, kind, url}) {
        const manual = ["Model guide", url];
        if (watched.includes(pid)) {
            return guide("watch", "Pair with Fn + Delete", [
                "Connect only the original adapter directly. Unplug the keyboard cable and switch to 2.4 GHz. If typing works, stop here.",
                "For an optional live check, open Devices → Pairing guide → Start watch in noCUE. Keep the service active and wait for the shortcut prompt.",
                "Hold Fn + Delete for two seconds. " + (pid === "2B02" ? "Look for rapid white flashes followed by solid white." : "Check the wireless indicator."),
                "Test typing without the cable. The watch allows two minutes. Waking an existing link cannot confirm a new pairing."
            ], [manual]);
        }
        if (["2B10", "2B11", "2B23"].includes(pid)) {
            return guide("k65", "Start with the adapter unplugged", [
                "Leave the original adapter unplugged and switch the keyboard to 2.4 GHz.",
                "Hold Fn + Delete for three seconds.",
                "Insert the adapter within 120 seconds while Delete and the indicator flash. Look for solid white and test typing wirelessly."
            ], [manual]);
        }
        if (pid === "0A54") {
            return guide("void", "Pair the VOID RGB ELITE headset", [
                "Check for VOID RGB ELITE Wireless on the label. Stop for VOID V2. Plug in the original receiver.",
                "Match the pinhole beside the LED to the picture in Corsair’s guide. Press it with a paper clip until the LED flashes rapidly.",
                "Hold the headset power button until the receiver light stays on. Test audio wirelessly."
            ], [manual]);
        }
        if (["2B2E", "2B25", "2B29"].includes(pid)) {
            return guide("hub", "Pair in Corsair Web Hub", [
                "Charge the mouse, select 2.4 GHz and connect its original receiver directly. Authorize only that receiver in Web Hub.",
                pid === "2B2E" ? "Open the receiver card’s three-dot menu, choose Pair and select the mouse."
                    : "Select the receiver, then Device Setting → Pair.",
                "Follow the prompts to completion and test pointer movement wirelessly. Avoid resets."
            ], [["Corsair Web Hub", "https://www.corsair.com/web-hub/index.html"], manual]);
        }
        if (pid === "2B43") {
            return guide("utility", "Pair in Corsair Firmware Update Utility", [
                "Only for SABRE v3 PRO PureVector ULTRALIGHT. Connect the original receiver by data cable and set the mouse to 2.4 GHz.",
                "Choose Add Device and authorize only the SABRE v3 PRO WIRELESS USB Receiver. Choose Pair from its three-dot menu. Stop at any update prompt.",
                "Hold left click, right click and the wheel button together for two seconds. Bring the mouse close while yellow flashes.",
                "Look for two seconds of solid yellow and test pointer movement."
            ], [["Corsair utility", "https://www.corsair.com/firmware-updater/index.html"], manual]);
        }
        if (kind === "mouse") {
            return guide("icue", "Pair the mouse in iCUE", [
                "Select 2.4 GHz. In iCUE, select the mouse and open Device Settings → USB Wireless Receiver Pairing → Pair.",
                "Connect the mouse by data cable and its original receiver directly to the PC. Choose Start Process.",
                "Wait for completion. Unplug the mouse cable and test movement and buttons."
            ], [["Mouse pairing", mouse], manual]);
        }
        if (kind === "headset") {
            return guide("icue", "Pair the headset in iCUE", [
                "Set the headset to wired USB mode. Connect the headset cable and its original receiver to separate rear USB ports.",
                "Select the receiver in iCUE. Choose Connections → Pair → Start Process and follow the prompts to completion.",
                "Switch to wireless and test audio."
            ], [["Headset pairing", headset]]);
        }
        const shortcuts = {
            "1B6E": "Hold Fn + F5 for two seconds.",
            "1BB6": "Hold Fn + Caps Lock to start adapter pairing.",
            "2B04": "The MAKR 75 needs its wireless module. Hold the wireless button to start pairing."
        };
        return guide("icue", "Pair the keyboard in iCUE", [
            "Connect the original adapter. Start receiver pairing in the keyboard’s Device Settings in iCUE. Stop if unavailable.",
            shortcuts[pid] || "Follow the keyboard manual to switch to SLIPSTREAM.",
            "Wait for completion and test typing wirelessly."
        ], [manual]);
    }

    // Only extract the documented fields from crates/ctl/src/pairing.rs. Radio
    // slots, watch results and adapter names must never populate cable inputs.
    function check(ok) {
        if (!ok) throw new Error("Use a saved noCUE pairing JSON report.");
    }
    const isPid = id => typeof id === "string" && /^[a-f0-9]{4}$/i.test(id);
    const isSlot = n => Number.isInteger(n) && n >= 1 && n <= 7;
    const isFlag = v => typeof v === "boolean";

    // Community reports can contain a user-entered product ID even when the
    // device is wireless. Only offer an ID lookup, never import it as a cable.
    function community(data) {
        const single = data.format === "noCUE report 1";
        const devices = single ? [data.device] : data.devices;
        check(["simulation", "service"].includes(data.source) && Array.isArray(devices)
            && devices.length >= 1 && devices.length <= 128);
        const lines = [data.source === "simulation" ? "Simulated community data." : "Saved community data."];
        for (const d of devices) {
            check(isFlag(d?.child) && isFlag(d.problem) && (d.observedPid === null || (isPid(d.observedPid) && !d.child)));
            if (single) {
                check(isPid(data.pid) && ["usb", "receiver", "bluetooth", "hub", "internal"].includes(data.connection)
                    && (d.observedPid === null || (data.pid === d.observedPid && data.connection === "usb")));
            }
            const id = single ? data.pid : d.observedPid;
            if (id && (single || models.has(id) || receivers.has(id))) {
                lines.push((d.observedPid ? "USB ID · " : "Entered ID · ") + identify(id));
            }
        }
        lines.push(lines.length === 1 ? "No pairing IDs in this file. Check the cable and receiver separately."
            : "Verify each ID separately. A community report cannot prove a pairing.");
        const blocked = devices.some(d => d.problem || ["disconnected", "failsafe", "blocked", "critical"].includes(d.cooling));
        if (blocked) lines.push("The report flags a device or cooling problem. Check it first.");
        return {lines, blocked};
    }

    function report(data) {
        const p = data?.pairing;
        if (!p && ["noCUE report 1", "noCUE observations 1"].includes(data?.format)) return community(data);
        if (p?.source === "offline") {
            check(["receiver", "bluetooth"].includes(p.mode) && Array.isArray(p.devices)
                && p.devices.length >= 1 && p.devices.length <= 3);
            const cables = p.devices.map(d => {
                check(isPid(d?.pid) && (d.vid === undefined || d.vid === "1B1C"));
                return d.pid.toUpperCase();
            });
            check(p.mode !== "bluetooth" || cables.length === 1);
            return {selection: {mode: cables.length > 1 ? "multipoint" : p.mode, cables},
                lines: ["Saved lookup. Verify the cable IDs against your devices. No receiver was identified."]};
        }
        if (p?.source === "watch") {
            check(watched.includes(p.pid) && isSlot(p.slot) && p.connected === true && p.association === "confirmed");
            return {lines: ["Saved watch for " + identify(p.pid) + " in slot " + p.slot +
                ". The file records a past confirmation only. Check the cable ID separately."]};
        }
        if (!p && data?.native_write === false && typeof data.usb_id === "string" && /^1B1C:[0-9A-F]{4}$/.test(data.usb_id)) {
            return {lines: ["Saved USB lookup for " + identify(data.usb_id) +
                ". This file has only one lookup ID. Enter all cable and receiver IDs separately."]};
        }
        check(p?.source === "snapshot" && isFlag(p.blocked) && isFlag(p.firmwareNeedsAttention)
            && Array.isArray(p.receivers) && p.receivers.length <= 64);
        const lines = [];
        if (p.firmwareNeedsAttention) lines.push("The file reports a firmware problem or pause. Resolve it first.");
        if (p.blocked) lines.push("The file reports blocked control. Check cooling and competing tools first.");
        if (!p.receivers.length) lines.push("No receiver was listed.");
        let blocked = p.blocked || p.firmwareNeedsAttention;
        for (const [index, r] of p.receivers.entries()) {
            check(isFlag(r?.receiverConnected) && [null, true, false].includes(r.listReadable)
                && [null, true, false].includes(r.mismatch) && Array.isArray(r.slots) && r.slots.length <= 7);
            // The CLI demo uses this fixed name but otherwise has the snapshot schema.
            const demo = r.name === "Demo SLIPSTREAM receiver";
            const label = (demo ? "Simulated receiver " : "Saved receiver ") + (index + 1) + " · ";
            if (r.mismatch) {
                lines.push(label + "A mismatch was reported. Check the original devices before pairing.");
                blocked = true;
            }
            if (!r.receiverConnected || r.listReadable !== true) {
                lines.push(label + (r.receiverConnected ? "No readable list. Pairing status unknown." : "Disconnected in this file."));
                continue;
            }
            if (!r.slots.length) {
                lines.push(label + (r.paired === false ? "No paired slot reported." : "No usable slot information."));
            }
            const used = new Set();
            for (const s of r.slots) {
                check(isSlot(s?.slot) && !used.has(s.slot));
                used.add(s.slot);
                const slot = label + "slot " + s.slot + " · ";
                if (s.type !== "known" || s.vid !== "1B1C" || !isPid(s.pid) || !isFlag(s.connected)
                    || s.paired !== true || r.paired !== true) {
                    lines.push(slot + "Unknown or unsupported radio device.");
                    continue;
                }
                const id = s.pid.toUpperCase();
                const status = s.connected ? "online in the file" : "offline or asleep in the file";
                const association = s.association === "confirmed" ? " · previously confirmed"
                    : s.association === "observed" ? " · change observed" : "";
                lines.push(slot + (models.has(id) ? identify(id) : id) + " · " + status + association);
            }
        }
        lines.push("These radio slots do not identify a USB receiver. Check each device on its cable.");
        return {lines, blocked};
    }

    // Windows PowerShell redirection can produce UTF-16LE with a byte order mark.
    const limit = 256 * 1024;
    function decode(bytes) {
        check(bytes.byteLength > 0 && bytes.byteLength <= limit);
        const encoding = bytes[0] === 0xff && bytes[1] === 0xfe ? "utf-16le" : "utf-8";
        return report(JSON.parse(new TextDecoder(encoding, {fatal: true}).decode(bytes)));
    }

    // A small synthetic counterpart to crates/core/src/pairing/watch.rs. Only
    // fixtures have the stable adapter token and clock that saved reports lack.
    function replay(pid, adapter, events) {
        const trace = [];
        const end = (state, reason) => ({state, reason, trace});
        const stop = reason => end("stopped", reason);
        const setup = plan({mode: "receiver", cables: [pid], receiver: adapter, original: true});
        if (setup.route !== "watch") return stop("This combination has no live shortcut check. Verify both product IDs.");
        let last = 0, initial, ready, pending;
        for (const e of events) {
            if (ready !== undefined && e.time >= ready + 120) return stop("Two minutes elapsed. Test the keyboard before trying again.");
            if (!Number.isFinite(e.time) || e.time < last || (initial && e.time === last)
                || e.time - last >= 5 || (ready === undefined && e.time >= 8)) {
                return stop("The readings stopped or arrived late. A new watch needs a fresh starting point.");
            }
            last = e.time;
            if (e.firmware) return stop("Firmware needs attention. Resolve it before pairing.");
            if (!e.adapter || !Array.isArray(e.slots) || e.slots.length > 1) {
                return stop("Use just the original receiver with a readable list and no extra peers.");
            }
            const [peer] = e.slots;
            if (e.slots.length && (!isSlot(peer?.slot) || peer.pid !== pid || !isFlag(peer.connected)
                || ![null, "observed", "confirmed"].includes(peer.association))) {
                return stop("Unexpected device or slot. Check the receiver and cable ID.");
            }
            if (!initial) {
                if (peer?.connected || peer?.association) return stop("A link already exists. Test typing before pairing again.");
                initial = {time: e.time, adapter: e.adapter, slot: peer?.slot};
                trace.push("First reading · no active link");
                continue;
            }
            if (e.adapter !== initial.adapter || (initial.slot !== undefined && peer?.slot !== initial.slot)) {
                return stop("The adapter or slot changed. Check the original devices.");
            }
            if (ready === undefined) {
                if (peer?.slot !== initial.slot || peer?.connected || peer?.association) return stop("The starting readings disagree.");
                if (e.time - initial.time >= 1) {
                    ready = e.time;
                    trace.push("Stable second reading · shortcut prompt");
                }
            } else if (pending !== undefined) {
                if (peer?.slot !== pending || !peer.association) return stop("The new slot could not be tracked. Check the receiver.");
                if (peer.association === "confirmed" && peer.connected) {
                    trace.push("Same slot · fresh online confirmation");
                    return end("confirmed", "The simulated keyboard is online in slot " + pending + ". On a real keyboard, test typing separately.");
                }
            } else if (peer?.association === "observed") {
                pending = peer.slot;
                trace.push("New entry observed in slot " + pending);
            } else if (peer?.connected && !peer.association) {
                return stop("The keyboard woke up. An existing connection cannot confirm a new pairing.");
            } else if (peer?.slot !== initial.slot || peer?.association) {
                return stop("A change was missed. One reading cannot confirm pairing.");
            }
        }
        return end("waiting", "No fresh online confirmation yet. A sleeping device may still be paired.");
    }

    function simulate(pid, scenario) {
        const adapter = scenario === "wrong" ? (pid === "2B02" ? "2B1B" : "1BDC") : models.get(pid)?.allowed[0];
        const reading = (time, association = null, connected = false) => ({
            time, adapter: "A", slots: [{slot: 1, pid, connected, association}]
        });
        const start = [reading(0), reading(1)];
        const seen = reading(2, "observed");
        const online = reading(3, "confirmed", true);
        const examples = {
            new: [seen, online],
            asleep: [seen, reading(3, "confirmed")],
            wake: [reading(2, null, true)],
            swapped: [seen, {...online, adapter: "B"}],
            extra: [{...seen, slots: [...seen.slots, {slot: 2}]}],
            firmware: [{...seen, firmware: true}],
            timeout: Array.from({length: 30}, (_, i) => reading(5 + i * 4))
        };
        return replay(pid, adapter, start.concat(examples[scenario] || []));
    }

    return {models, receivers, lookupOnly, watched, identify, product, plan, report, limit, decode, replay, simulate};
})();

if (typeof module !== "undefined") module.exports = Pairing;
