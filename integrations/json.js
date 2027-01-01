// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// JSON.parse keeps only the final value of a repeated field. Validate syntax
// first, then scan the original keys, leaving quoted text and arrays intact.
function parseUniqueJson(text, maxObjectDepth = 8) {
  const value = JSON.parse(text);
  const stack = [];
  for (const [token] of text.matchAll(/"(?:\\.|[^"\\])*"\s*:?|[{}]/g)) {
    if (token === "{") {
      if (stack.length >= maxObjectDepth) throw new Error("Too many nested JSON objects.");
      stack.push(new Set());
    } else if (token === "}") {
      stack.pop();
    } else if (token.endsWith(":")) {
      const name = JSON.parse(token.slice(0, -1));
      const seen = stack.at(-1);
      if (seen.has(name)) throw new Error("Repeated JSON field. Check the file before importing.");
      seen.add(name);
    }
  }
  return value;
}

if (typeof module !== "undefined") module.exports = parseUniqueJson;
