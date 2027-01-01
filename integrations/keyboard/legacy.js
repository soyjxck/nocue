// SPDX-License-Identifier: GPL-3.0-or-later
// Offline files only. Product IDs, LED addresses and colour packing follow the
// protocol facts in noCUE crates/legacy/src/{model,layout,lights}.rs.
"use strict";

const LegacyLighting = (() => {
    const format = "nocue/legacy-lighting/1";
    const redK70 = new Map([["1B36", "K70 LUX (red)"], ["1B3A", "K70 RAPIDFIRE (red)"]]);
    const limited = ["1B17", "1B13", "1B11", "1B15"];
    const isDraft = data => data?.format === format;
    // These PIDs can also appear in ordinary full-depth backups.
    const isPacked = data => isDraft(data) && limited.includes(data.pid);
    const validName = text => typeof text === "string" && text.length <= 15 && /^(?:[^\p{C}\p{Z}]| )*$/u.test(text);
    const byte = n => Number.isInteger(n) && n >= 0 && n <= 255;
    const hex = n => n.toString(16).toUpperCase().padStart(2, "0");
    const channel = (color, plane) => parseInt(color.slice(1 + 2 * plane, 3 + 2 * plane), 16);

    // Display all eight levels with black and white at the endpoints. Taking
    // the top three bits again recovers the original level exactly.
    const display = level => hex(Math.round(level * 255 / 7));
    const preview = color => "#" + [0, 1, 2].map(p => display(channel(color, p) >> 5)).join("");

    function pack(colors) {
        const bytes = [];
        for (let p = 0; p < 3; p++) {
            const code = i => 7 - (channel(colors[i], p) >> 5);
            for (let i = 0; i < 144; i += 2) bytes.push(code(i) | (code(i + 1) << 4));
        }
        return bytes;
    }

    function unpack(bytes, red) {
        if (!Array.isArray(bytes) || bytes.length !== 216 || !bytes.every(n => byte(n) && !(n & 0x88))) {
            throw new Error("Expected 216 packed bytes with two levels from 0 to 7 per byte.");
        }
        if (red && bytes.slice(72).some(n => n !== 0x77)) {
            throw new Error("The first red STRAFE needs dark green and blue channels.");
        }
        return Array.from({length: 144}, (_, i) => "#" + [0, 1, 2].map(p => {
            const pair = bytes[72 * p + Math.floor(i / 2)];
            return display(7 - ((pair >> (4 * (i % 2))) & 7));
        }).join(""));
    }

    // Start with the editor's own K95 ANSI sample. Files cannot supply labels
    // or addresses. Unlisted positions still survive an import and export.
    function rows(pid, layout, sample) {
        return sample.filter(([first]) => (first[0] !== "G1" || pid === "1B11") &&
            (first[0] !== "Num" || pid !== "1B17")).map(line => {
            if (layout === "ANSI") return line;
            return line.flatMap(key => {
                switch (key[0]) {
                    case "Backslash": return [];
                    case "Enter": return [["ISO1", 114], key];
                    case "LShift": return [key, ["ISO2", 16]];
                    default: return [key];
                }
            });
        });
    }

    function create(pid, layout) {
        const draft = {format, pid, layout};
        if (redK70.has(pid)) {
            return {...draft, firmware: "0308", slot: 1, names: {profile: "Desktop", slot: "Mode 1"},
                brightness: Array(144).fill(112)};
        }
        return {...draft, packed: pack(Array(144).fill(pid === "1B15" ? "#700000" : "#194853"))};
    }

    function read(draft, sample) {
        if (!isDraft(draft) || (!redK70.has(draft.pid) && !isPacked(draft)) ||
            !["ANSI", "ISO"].includes(draft.layout)) {
            throw new Error("Choose a supported offline keyboard and an ANSI or ISO layout.");
        }
        const {pid, layout} = draft;
        const data = {format, pid, layout, rows: rows(pid, layout, sample)};
        if (isPacked(draft)) {
            if (Object.keys(draft).length !== 4) throw new Error("Unexpected packed lighting field.");
            return {...data, colors: unpack(draft.packed, pid === "1B15")};
        }
        const {firmware, slot, names, brightness} = draft;
        if (firmware !== "0308" || slot !== 1 || Object.keys(draft).length !== 7) {
            throw new Error("Red K70 drafts support only slot 1 on firmware 3.08.");
        }
        if (!validName(names?.profile) || !validName(names?.slot) || Object.keys(names).length !== 2) {
            throw new Error("Both names must fit 15 printable UTF-16 units each.");
        }
        if (!Array.isArray(brightness) || brightness.length !== 144 || !brightness.every(byte)) {
            throw new Error("Expected 144 red brightness values from 0 to 255.");
        }
        return {...data, firmware, slot, names, colors: brightness.map(n => "#" + hex(n) + "0000")};
    }

    function write(source, state) {
        const {pid, layout} = source;
        if (isPacked(source)) return {format, pid, layout, packed: pack(state.colors)};
        return {format, pid, layout, firmware: source.firmware, slot: source.slot,
            names: state.names, brightness: state.colors.map(color => channel(color, 0))};
    }

    return {redK70, isDraft, isPacked, validName, preview, create, read, write};
})();

if (typeof module !== "undefined") module.exports = LegacyLighting;
