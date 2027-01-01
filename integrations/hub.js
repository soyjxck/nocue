// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// Under file: a browser may block clipboard writes. Keep the address or
// command selectable and reveal the shortcut only when automatic copy fails.
const feedback = document.getElementById("feedback");
let clear;
function announce(text) {
    window.clearTimeout(clear);
    feedback.textContent = text;
    clear = window.setTimeout(() => { feedback.textContent = ""; }, 4000);
}

for (const button of document.querySelectorAll("button[data-copy]")) {
    const source = document.getElementById(button.dataset.copy);
    button.hidden = false;
    button.addEventListener("click", async () => {
        try {
            await navigator.clipboard.writeText(source.textContent);
            announce("Copied to the clipboard.");
        } catch {
            const range = document.createRange();
            range.selectNodeContents(source);
            const select = window.getSelection();
            if (select) {
                select.removeAllRanges();
                select.addRange(range);
                announce("Press Ctrl+C to copy the selected text.");
            } else {
                announce("Select the text and press Ctrl+C to copy.");
            }
        }
    });
}

// Keep the section marker aligned when a reader scrolls without using the menu.
const menu = [...document.querySelectorAll("nav a")].map(link => ({
    link,
    section: document.getElementById(link.hash.slice(1))
}));
function mark() {
    let current = menu[0];
    const bottom = window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 2;
    for (const item of menu) {
        if (item.section.getBoundingClientRect().top <= window.innerHeight * 0.28) current = item;
    }
    if (bottom) {
        // Two nearby anchors can end at the same scroll position.
        const chosen = menu.find(item => item.link.hash === window.location.hash);
        current = chosen && chosen.section.getBoundingClientRect().top >= 0 ? chosen : menu[menu.length - 1];
    }
    for (const item of menu) {
        if (item === current) item.link.setAttribute("aria-current", "location");
        else item.link.removeAttribute("aria-current");
    }
}
mark();
window.addEventListener("scroll", mark, { passive: true });
window.addEventListener("hashchange", mark);
window.addEventListener("resize", mark);
document.addEventListener("toggle", mark, true);
