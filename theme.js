// SPDX-License-Identifier: GPL-3.0-or-later
// Run before the stylesheet so a saved override applies on the first paint.
(() => {
  const key = "nocue.site.theme";
  const system = window.matchMedia("(prefers-color-scheme: dark)");
  let preference = "system";

  function apply(value) {
    preference = value === "light" || value === "dark" ? value : "system";
    const automatic = system.matches ? "dark" : "light";
    document.documentElement.dataset.theme = preference === "system" ? automatic : preference;
    const selected = document.querySelector('input[name="appearance"][value="' + preference + '"]');
    if (selected) selected.checked = true;
  }

  function restore() {
    try {
      apply(localStorage.getItem(key));
    } catch {
      apply(preference);
    }
  }

  restore();
  system.addEventListener("change", () => apply(preference));
  window.addEventListener("storage", (event) => {
    if (event.key === key || event.key === null) restore();
  });
  document.addEventListener("DOMContentLoaded", () => {
    apply(preference);
    const picker = document.querySelector(".themes");
    picker.hidden = false;
    picker.addEventListener("change", (event) => {
      apply(event.target.value);
      try {
        if (preference === "system") localStorage.removeItem(key);
        else localStorage.setItem(key, preference);
      } catch {
        // Private browsing can restrict storage. Keep the choice for this page.
      }
    });
  });
})();
