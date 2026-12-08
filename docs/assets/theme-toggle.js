/* Syncs dark/light theme (data-mode + sd-site-mode) across all subpages. */
(function () {
  "use strict";
  var root = document.documentElement;
  try {
    var saved = localStorage.getItem("sd-site-mode");
    var mode = (saved === "light" || saved === "dark")
      ? saved
      : (window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark");
    root.dataset.mode = mode;
  } catch (e) {
    root.dataset.mode = "dark";
  }

  var sunSvg = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32l1.41 1.41M2 12h2m16 0h2M4.93 19.07l1.41-1.41m11.32-11.32l1.41-1.41"/></svg>';
  var moonSvg = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>';

  document.addEventListener("DOMContentLoaded", function () {
    var btn = document.getElementById("mode-toggle");
    if (!btn) return;
    function sync(mode) {
      root.dataset.mode = mode;
      var isLight = mode === "light";
      btn.innerHTML = isLight ? moonSvg : sunSvg;
      btn.setAttribute("aria-pressed", String(isLight));
      btn.title = isLight ? "Switch to dark theme" : "Switch to light theme";
    }
    sync(root.dataset.mode === "light" ? "light" : "dark");
    btn.addEventListener("click", function () {
      var next = root.dataset.mode === "light" ? "dark" : "light";
      try { localStorage.setItem("sd-site-mode", next); } catch (e) {}
      sync(next);
    });
    if (window.matchMedia) {
      var mq = window.matchMedia("(prefers-color-scheme: light)");
      mq.addEventListener("change", function (ev) {
        try {
          if (localStorage.getItem("sd-site-mode")) return;
        } catch (e) {}
        sync(ev.matches ? "light" : "dark");
      });
    }
  });
})();
