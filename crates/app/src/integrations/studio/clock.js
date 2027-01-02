// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";
// Keep at most one tick pending if the browser suspends the page.
let pending = false;
self.onmessage = () => { pending = false; };
setInterval(() => {
  if (pending) return;
  pending = true;
  self.postMessage(null);
},84);
