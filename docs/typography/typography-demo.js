(function () {
  "use strict";

  var SPLIT_PRESETS = {
    legacy: {
      label: "Legacy GTK4 Auto",
      src: "../screenshots/typography/panel-legacy.png?v=3",
      alt: "Legacy GTK4 automatic unhinted terminal font render",
      spec: "Hinting: None · Antialias: Grayscale · Hint Metrics: Off · Weight: Regular"
    },
    crisp4k: {
      label: "Crisp 4K (Default)",
      src: "../screenshots/typography/panel-crisp4k.png?v=3",
      alt: "Crisp 4K Cairo manual-hinted terminal font render",
      spec: "Hinting: Slight · Antialias: Grayscale · Hint Metrics: On · Weight: Regular"
    },
    qd_oled: {
      label: "QD-OLED Soft",
      src: "../screenshots/typography/panel-qd_oled.png?v=3",
      alt: "QD-OLED anti-halation medium-weight grayscale render",
      spec: "Hinting: Slight · Antialias: Grayscale · Contrast: Soft OLED · Weight: Medium"
    },
    subpixel: {
      label: "IPS Subpixel RGB",
      src: "../screenshots/typography/panel-subpixel.png?v=3",
      alt: "IPS LCD Subpixel RGB terminal font render",
      spec: "Hinting: Slight · Antialias: Subpixel RGB · Hint Metrics: On · Weight: Regular"
    },
    sharp_bold: {
      label: "Sharp Grid + Medium",
      src: "../screenshots/typography/panel-sharp_bold.png?v=3",
      alt: "Full hinting with Medium stroke weight render",
      spec: "Hinting: Full · Antialias: Grayscale · Hint Metrics: On · Weight: Medium"
    }
  };

  function initChrome() {
    function activateTab(tabs, tab) {
      tabs.forEach(function (t) {
        var on = t === tab;
        t.setAttribute("aria-selected", String(on));
        var panel = document.getElementById(t.getAttribute("aria-controls"));
        if (panel) panel.hidden = !on;
      });
    }

    document.querySelectorAll("[role='tablist']").forEach(function (list) {
      var tabs = Array.prototype.slice.call(list.querySelectorAll("[role='tab']"));
      tabs.forEach(function (tab, idx) {
        tab.addEventListener("click", function () { activateTab(tabs, tab); });
        tab.addEventListener("keydown", function (e) {
          var nextIdx = null;
          if (e.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
          else if (e.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
          else if (e.key === "Home") nextIdx = 0;
          else if (e.key === "End") nextIdx = tabs.length - 1;
          if (nextIdx === null) return;
          e.preventDefault();
          tabs[nextIdx].focus();
          activateTab(tabs, tabs[nextIdx]);
        });
      });
    });

    function syncHashTab() {
      var id = location.hash === "#workbench"
        ? "tab-typo-workbench"
        : (location.hash === "#eyetest" ? "tab-typo-eyetest" : null);
      if (!id) return;
      var btn = document.getElementById(id);
      if (btn) btn.click();
    }
    window.addEventListener("hashchange", syncHashTab);
    syncHashTab();

    document.querySelectorAll("[data-copy]").forEach(function (btn) {
      var orig = btn.textContent;
      btn.addEventListener("click", async function () {
        var target = document.getElementById(btn.dataset.copy);
        if (!target) return;
        try {
          await navigator.clipboard.writeText(target.textContent);
          btn.textContent = "Copied";
        } catch (e) {
          btn.textContent = "Select & copy";
        }
        setTimeout(function () { btn.textContent = orig; }, 1800);
      });
    });

    var root = document.documentElement;
    var modeBtn = document.getElementById("mode-toggle");
    if (modeBtn) {
      var sunSvg = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32l1.41 1.41M2 12h2m16 0h2M4.93 19.07l1.41-1.41m11.32-11.32l1.41-1.41"/></svg>';
      var moonSvg = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>';

      function syncMode(mode) {
        root.dataset.mode = mode;
        var isLight = mode === "light";
        modeBtn.innerHTML = isLight ? moonSvg : sunSvg;
        modeBtn.setAttribute("aria-pressed", String(isLight));
        modeBtn.title = isLight ? "Switch to dark theme" : "Switch to light theme";
      }
      syncMode(root.dataset.mode === "light" ? "light" : "dark");
      modeBtn.addEventListener("click", function () {
        var next = root.dataset.mode === "light" ? "dark" : "light";
        try { localStorage.setItem("sd-site-mode", next); } catch (e) {}
        syncMode(next);
      });
    }
  }

  function initSplitCompare() {
    var stage = document.getElementById("typo-compare-stage");
    var beforeBox = document.getElementById("typo-compare-before");
    var divider = document.getElementById("typo-compare-divider");
    var handle = document.getElementById("typo-compare-handle");
    var imgLeft = document.getElementById("typo-img-left");
    var imgRight = document.getElementById("typo-img-right");
    var labelLeft = document.getElementById("typo-label-left");
    var labelRight = document.getElementById("typo-label-right");
    var specLeft = document.getElementById("typo-spec-left");
    var specRight = document.getElementById("typo-spec-right");
    var loupeBtn = document.getElementById("typo-loupe-toggle");
    var loupeGrid = document.getElementById("typo-loupe-grid");
    var loupeLeft = document.getElementById("typo-loupe-left");
    var loupeRight = document.getElementById("typo-loupe-right");
    var loupeLeftName = document.getElementById("typo-loupe-left-name");
    var loupeRightName = document.getElementById("typo-loupe-right-name");
    if (!stage || !beforeBox || !divider || !handle) return;

    var state = { left: "legacy", right: "crisp4k", pct: 50, loupe: false, fx: 0.30, fy: 0.34 };
    var dragging = false;

    function updateLoupeBg() {
      if (!loupeLeft || !loupeRight) return;
      var l = SPLIT_PRESETS[state.left];
      var r = SPLIT_PRESETS[state.right];
      if (loupeLeftName) loupeLeftName.textContent = l.label;
      if (loupeRightName) loupeRightName.textContent = r.label;
      loupeLeft.style.backgroundImage = 'url("' + l.src + '")';
      loupeRight.style.backgroundImage = 'url("' + r.src + '")';
      if (!state.loupe) return;
      var natW = (imgLeft && imgLeft.naturalWidth) || 920;
      var natH = (imgLeft && imgLeft.naturalHeight) || 408;
      var zoom = 2;
      var bgW = natW * zoom;
      var bgH = natH * zoom;
      var boxW = loupeLeft.clientWidth || 440;
      var boxH = loupeLeft.clientHeight || 140;
      var minX = Math.min(0, boxW - bgW);
      var minY = Math.min(0, boxH - bgH);
      var bgX = Math.round(Math.max(minX, Math.min(0, -(state.fx * bgW - boxW / 2))));
      var bgY = Math.round(Math.max(minY, Math.min(0, -(state.fy * bgH - boxH / 2))));
      var sizeStr = bgW + "px " + bgH + "px";
      var posStr = bgX + "px " + bgY + "px";
      loupeLeft.style.backgroundSize = sizeStr;
      loupeLeft.style.backgroundPosition = posStr;
      loupeRight.style.backgroundSize = sizeStr;
      loupeRight.style.backgroundPosition = posStr;
    }

    function setPct(pct) {
      state.pct = Math.max(5, Math.min(95, pct));
      var rightClip = (100 - state.pct).toFixed(2) + "%";
      var leftPos = state.pct.toFixed(2) + "%";
      beforeBox.style.clipPath = "inset(0 " + rightClip + " 0 0)";
      divider.style.left = leftPos;
      handle.style.left = leftPos;
      stage.setAttribute("aria-valuenow", String(Math.round(state.pct)));
    }

    function syncPresets() {
      var l = SPLIT_PRESETS[state.left];
      var r = SPLIT_PRESETS[state.right];
      if (imgLeft) { imgLeft.src = l.src; imgLeft.alt = l.alt; }
      if (imgRight) { imgRight.src = r.src; imgRight.alt = r.alt; }
      if (labelLeft) labelLeft.textContent = l.label;
      if (labelRight) labelRight.textContent = r.label;
      if (specLeft) specLeft.innerHTML = "<strong>" + l.label + "</strong>" + l.spec;
      if (specRight) specRight.innerHTML = "<strong>" + r.label + "</strong>" + r.spec;

      document.querySelectorAll("[data-split-side]").forEach(function (btn) {
        var side = btn.dataset.splitSide;
        var active = btn.dataset.preset === state[side];
        btn.setAttribute("aria-pressed", String(active));
      });
      updateLoupeBg();
    }

    function moveFromClient(clientX, clientY) {
      var rect = stage.getBoundingClientRect();
      if (rect.width <= 0) return;
      var pct = ((clientX - rect.left) / rect.width) * 100;
      state.fx = Math.max(0.08, Math.min(0.92, (clientX - rect.left) / rect.width));
      if (rect.height > 0 && typeof clientY === "number") {
        state.fy = Math.max(0.12, Math.min(0.88, (clientY - rect.top) / rect.height));
      }
      setPct(pct);
      updateLoupeBg();
    }

    stage.addEventListener("dragstart", function (e) { e.preventDefault(); });
    stage.addEventListener("pointerdown", function (e) {
      e.preventDefault();
      dragging = true;
      if (stage.setPointerCapture) stage.setPointerCapture(e.pointerId);
      moveFromClient(e.clientX, e.clientY);
    });
    stage.addEventListener("pointermove", function (e) {
      var rect = stage.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0 && state.loupe) {
        state.fx = Math.max(0.08, Math.min(0.92, (e.clientX - rect.left) / rect.width));
        state.fy = Math.max(0.12, Math.min(0.88, (e.clientY - rect.top) / rect.height));
        updateLoupeBg();
      }
      if (!dragging) return;
      e.preventDefault();
      moveFromClient(e.clientX, e.clientY);
    });
    window.addEventListener("pointerup", function () { dragging = false; });
    stage.addEventListener("keydown", function (e) {
      var step = e.shiftKey ? 10 : 2;
      if (e.key === "ArrowLeft") { e.preventDefault(); setPct(state.pct - step); }
      else if (e.key === "ArrowRight") { e.preventDefault(); setPct(state.pct + step); }
      else if (e.key === "Home") { e.preventDefault(); setPct(5); }
      else if (e.key === "End") { e.preventDefault(); setPct(95); }
    });

    document.querySelectorAll("[data-split-side]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var side = btn.dataset.splitSide;
        var preset = btn.dataset.preset;
        if (!SPLIT_PRESETS[preset]) return;
        state[side] = preset;
        syncPresets();
      });
    });

    if (loupeBtn && loupeGrid) {
      loupeBtn.addEventListener("click", function () {
        state.loupe = !state.loupe;
        loupeBtn.setAttribute("aria-pressed", String(state.loupe));
        loupeGrid.hidden = !state.loupe;
        if (state.loupe) requestAnimationFrame(updateLoupeBg);
      });
    }
    if (imgLeft) imgLeft.addEventListener("load", updateLoupeBg);

    setPct(50);
    syncPresets();
  }

  function defaultConfig() {
    return {
      fontFamily: "",
      fallbackFontFamily: "",
      fontSize: 10.0,
      expandedSize: null,
      fontWeight: "regular",
      wght: null,
      hintStyle: "slight",
      antialias: "gray",
      contrast: "crisp",
      hintMetrics: true,
      cursorShape: "block",
      cursorBlink: "system",
      paddingPx: 2,
      cellHeight: 1.0,
      cellWidth: 1.0,
      shaping: true,
      boldBright: false
    };
  }

  function cloneConfig(c) { return JSON.parse(JSON.stringify(c)); }

  var WEIGHT_LABELS = { regular: "Regular", medium: "Medium", semibold: "Semibold", bold: "Bold" };
  var WEIGHT_NUMERIC = { regular: 400, medium: 500, semibold: 600, bold: 700 };
  var HINT_LABELS = { slight: "Slight", medium: "Medium", full: "Full", none: "None", system: "System" };
  var AA_LABELS = {
    gray: "Grayscale",
    "subpixel-rgb": "Subpixel RGB",
    "subpixel-bgr": "Subpixel BGR",
    "subpixel-vrgb": "Subpixel VRGB",
    "subpixel-vbgr": "Subpixel VBGR",
    system: "System"
  };
  var CONTRAST_LABELS = { crisp: "Crisp 100%", "soft-oled": "Soft OLED", "low-glare-warm": "Low-Glare Warm" };
  var CONTRAST_FG = { crisp: "#edf1f5", "soft-oled": "#d5dae0", "low-glare-warm": "#e6dccb" };
  var CURSOR_SHAPE_LABELS = { block: "Block", ibeam: "I-Beam", underline: "Underline" };
  var CURSOR_BLINK_LABELS = { system: "System", off: "Off", on: "On" };

  function renderSampleHtml(cfg) {
    var cursorClass = "typo-cursor shape-" + cfg.cursorShape + (cfg.cursorBlink !== "off" ? " is-blinking" : "");
    var iconHint = cfg.fallbackFontFamily ? '<span class="tok-ok">&#9881;</span> ' : "";
    return (
      '<span class="tok-dim">&#9679; claude-opus-4-6 &middot; ~/Github/super-desktop (master) &middot; 4K 1.25&times;</span>\n' +
      '<span class="tok-ok">&rsaquo;</span> Fix blurry Wayland fractional scaling &amp; wire live typography previews\n' +
      '<span class="tok-box">&#9679; Read</span>(<span class="tok-fn">src/styles.rs</span>, <span class="tok-fn">src/terminal_font.rs</span>) <span class="tok-dim">&mdash; 148 lines</span>\n' +
      '<span class="tok-dim">GTK4 defaults to unhinted automatic scaling under 1.25&times;, softening vertical stems across code, prose, and 0O1lI != 10 operators.</span>\n' +
      '<span class="tok-del">- settings.set_gtk_font_rendering(Automatic); // soft</span>\n' +
      '<span class="tok-add">+ opts.set_hint_style(Slight); opts.set_hint_metrics(On);</span>\n' +
      '<span class="tok-kw">pub fn</span> <span class="tok-fn">render</span>(px: <span class="tok-ty">f64</span>) -&gt; <span class="tok-ty">bool</span> { px &gt;= 1.0 &amp;&amp; a !== b }\n' +
      '<span class="tok-box">&boxdr;&boxh;&boxhd;&boxh;&boxdl;</span> ' +
      iconHint +
      '<span class="tok-ok">&#10003; 1005 passed</span> &middot; &#1055;&#1088;&#1080;&#1074;&#1110;&#1090; 4K! <span class="' + cursorClass + '"></span>'
    );
  }

  function computePhysicalCell(pt, s, cellH, hintMetrics) {
    var rawLogical = pt * 1.3333 * cellH;
    var logicalCell = hintMetrics ? Math.round(rawLogical) : rawLogical;
    var phys = logicalCell * s;
    var err = Math.abs(phys - Math.round(phys));
    return { logical: logicalCell, phys: phys, err: err, snapped: hintMetrics && err <= 0.05 };
  }

  function applyPreviewStyle(el, card, cfg, viewMode, displayScale) {
    if (!el || !card) return;
    var scaleVal = typeof displayScale === "number" ? displayScale : 1.0;
    var activePt = viewMode === "expanded"
      ? (cfg.expandedSize !== null ? cfg.expandedSize : Math.min(32.0, cfg.fontSize + 1.0))
      : cfg.fontSize;
    var famList = [];
    if (cfg.fontFamily) famList.push('"' + cfg.fontFamily + '"');
    else famList.push('"JetBrainsMono Nerd Font"', '"JetBrains Mono"');
    if (cfg.fallbackFontFamily) famList.push('"' + cfg.fallbackFontFamily + '"');
    famList.push("ui-monospace", "monospace");

    var pxSize = Math.round(activePt * 1.32 * 10) / 10;
    var linePx = (1.32 * cfg.cellHeight).toFixed(2);
    var letterEm = ((cfg.cellWidth - 1.0) * 0.42).toFixed(3) + "em";
    var numWeight = cfg.wght !== null ? cfg.wght : (WEIGHT_NUMERIC[cfg.fontWeight] || 400);

    var snap = computePhysicalCell(activePt, scaleVal, cfg.cellHeight, cfg.hintMetrics);
    var blurPx = 0;
    if (cfg.hintStyle === "none") blurPx += 0.42;
    else if (cfg.hintStyle === "system") blurPx += 0.28;
    if (!cfg.hintMetrics) blurPx += 0.22;
    if (!snap.snapped) blurPx += Math.min(0.45, 0.16 + snap.err * 0.55);

    var filters = [];
    if (blurPx > 0.01) filters.push("blur(" + blurPx.toFixed(2) + "px)");
    if (cfg.hintStyle === "full") filters.push("contrast(1.12)");
    else if (cfg.hintStyle === "medium") filters.push("contrast(1.06)");

    el.innerHTML = renderSampleHtml(cfg);
    el.style.fontFamily = famList.join(", ");
    el.style.fontSize = pxSize + "px";
    el.style.lineHeight = linePx;
    el.style.letterSpacing = letterEm;
    el.style.fontWeight = String(numWeight);
    el.style.fontVariationSettings = cfg.wght !== null ? '"wght" ' + cfg.wght : "";
    el.style.webkitTextStroke = numWeight > 450 ? (((numWeight - 400) / 900).toFixed(2) + "px currentColor") : "";
    el.style.fontVariantLigatures = cfg.shaping ? "normal" : "none";
    el.style.color = CONTRAST_FG[cfg.contrast] || "#edf1f5";
    el.style.filter = filters.join(" ");

    el.classList.toggle("is-bold-bright", Boolean(cfg.boldBright));
    el.classList.toggle("is-aa-rgb", cfg.antialias === "subpixel-rgb");
    el.classList.toggle("is-aa-bgr", cfg.antialias === "subpixel-bgr");
    el.classList.toggle("is-aa-vrgb", cfg.antialias === "subpixel-vrgb");
    el.classList.toggle("is-aa-vbgr", cfg.antialias === "subpixel-vbgr");

    card.style.padding = Math.max(4, cfg.paddingPx + 6) + "px";
  }

  function computeDiffs(active, draft) {
    var d = [];
    var fmtFam = function (f) { return f || "System"; };
    var fmtFb = function (f) { return f || "None"; };
    var fmtExp = function (v) { return v === null ? "Auto (+1 pt)" : v.toFixed(1) + " pt"; };
    var fmtWght = function (w) { return w === null ? "Off" : "wght " + w; };

    if (active.fontFamily !== draft.fontFamily) d.push(["Family", fmtFam(active.fontFamily), fmtFam(draft.fontFamily), "diff-wb-family"]);
    if (active.fallbackFontFamily !== draft.fallbackFontFamily) d.push(["Fallback", fmtFb(active.fallbackFontFamily), fmtFb(draft.fallbackFontFamily), "diff-wb-fallback"]);
    if (Math.abs(active.fontSize - draft.fontSize) > 1e-6) d.push(["Size", active.fontSize.toFixed(1) + " pt", draft.fontSize.toFixed(1) + " pt", "diff-wb-size"]);
    if (active.expandedSize !== draft.expandedSize) d.push(["Expanded", fmtExp(active.expandedSize), fmtExp(draft.expandedSize), "diff-wb-expanded"]);
    if (active.fontWeight !== draft.fontWeight) d.push(["Weight", WEIGHT_LABELS[active.fontWeight], WEIGHT_LABELS[draft.fontWeight], "diff-wb-weight"]);
    if (active.wght !== draft.wght) d.push(["wght", fmtWght(active.wght), fmtWght(draft.wght), "diff-wb-wght"]);
    if (active.hintStyle !== draft.hintStyle) d.push(["Hinting", HINT_LABELS[active.hintStyle], HINT_LABELS[draft.hintStyle], "diff-wb-hint"]);
    if (active.antialias !== draft.antialias) d.push(["Antialias", AA_LABELS[active.antialias], AA_LABELS[draft.antialias], "diff-wb-aa"]);
    if (active.contrast !== draft.contrast) d.push(["Contrast", CONTRAST_LABELS[active.contrast], CONTRAST_LABELS[draft.contrast], "diff-wb-contrast"]);
    if (active.hintMetrics !== draft.hintMetrics) d.push(["Grid snap", active.hintMetrics ? "On" : "Off", draft.hintMetrics ? "On" : "Off", "diff-wb-metrics"]);
    if (active.cursorShape !== draft.cursorShape || active.cursorBlink !== draft.cursorBlink) {
      d.push([
        "Cursor",
        CURSOR_SHAPE_LABELS[active.cursorShape] + "/" + CURSOR_BLINK_LABELS[active.cursorBlink],
        CURSOR_SHAPE_LABELS[draft.cursorShape] + "/" + CURSOR_BLINK_LABELS[draft.cursorBlink],
        "diff-wb-cursor"
      ]);
    }
    if (active.paddingPx !== draft.paddingPx) d.push(["Padding", active.paddingPx + " px", draft.paddingPx + " px", "diff-wb-padding"]);
    if (Math.abs(active.cellHeight - draft.cellHeight) > 1e-6) d.push(["Line", active.cellHeight.toFixed(2) + "×", draft.cellHeight.toFixed(2) + "×", "diff-wb-line"]);
    if (Math.abs(active.cellWidth - draft.cellWidth) > 1e-6) d.push(["Char", active.cellWidth.toFixed(2) + "×", draft.cellWidth.toFixed(2) + "×", "diff-wb-width"]);
    if (active.shaping !== draft.shaping) d.push(["Shaping", active.shaping ? "On" : "Off", draft.shaping ? "On" : "Off", "diff-wb-shaping"]);
    if (active.boldBright !== draft.boldBright) d.push(["Bold bright", active.boldBright ? "On" : "Off", draft.boldBright ? "On" : "Off", "diff-wb-bright"]);
    return d;
  }

  function applyPreset(cfg, name) {
    var next = cloneConfig(cfg);
    if (name === "crisp_4k") {
      next.hintStyle = "slight"; next.antialias = "gray"; next.hintMetrics = true; next.shaping = true;
    } else if (name === "qd_oled") {
      next.hintStyle = "slight"; next.antialias = "gray"; next.hintMetrics = true; next.shaping = true;
      next.contrast = "soft-oled"; next.fontWeight = "medium"; next.cursorBlink = "off";
    } else if (name === "ips_lcd") {
      next.hintStyle = "slight"; next.antialias = "subpixel-rgb"; next.hintMetrics = true; next.shaping = true; next.contrast = "crisp";
    } else if (name === "retina_4k") {
      next.hintStyle = "none"; next.antialias = "gray"; next.hintMetrics = false; next.shaping = true; next.contrast = "crisp";
    } else if (name === "sharp_grid") {
      next.hintStyle = "full"; next.antialias = "gray"; next.hintMetrics = true; next.shaping = true;
    } else if (name === "system_default") {
      next.hintStyle = "system"; next.antialias = "system"; next.hintMetrics = true; next.shaping = true;
    }
    return next;
  }

  function buildCliText(active, draft, perMonitor) {
    var pairs = [];
    if (active.fontFamily !== draft.fontFamily) pairs.push(["terminalFontFamily", draft.fontFamily ? JSON.stringify(draft.fontFamily) : "null"]);
    if (active.fallbackFontFamily !== draft.fallbackFontFamily) pairs.push(["terminalFallbackFontFamily", draft.fallbackFontFamily ? JSON.stringify(draft.fallbackFontFamily) : "null"]);
    if (Math.abs(active.fontSize - draft.fontSize) > 1e-6) pairs.push(["terminalFontSize", draft.fontSize.toFixed(1)]);
    if (active.expandedSize !== draft.expandedSize) pairs.push(["terminalExpandedFontSize", draft.expandedSize === null ? "null" : draft.expandedSize.toFixed(1)]);
    if (active.fontWeight !== draft.fontWeight) pairs.push(["terminalFontWeight", JSON.stringify(draft.fontWeight)]);
    if (active.wght !== draft.wght) pairs.push(["terminalFontWeightVariation", draft.wght === null ? "null" : String(draft.wght)]);
    if (active.hintStyle !== draft.hintStyle) pairs.push(["terminalHintStyle", JSON.stringify(draft.hintStyle)]);
    if (active.antialias !== draft.antialias) pairs.push(["terminalAntialias", JSON.stringify(draft.antialias)]);
    if (active.contrast !== draft.contrast) pairs.push(["terminalContrast", JSON.stringify(draft.contrast)]);
    if (active.hintMetrics !== draft.hintMetrics) pairs.push(["terminalHintMetrics", String(draft.hintMetrics)]);
    if (active.cursorShape !== draft.cursorShape) pairs.push(["terminalCursorShape", JSON.stringify(draft.cursorShape)]);
    if (active.cursorBlink !== draft.cursorBlink) pairs.push(["terminalCursorBlink", JSON.stringify(draft.cursorBlink)]);
    if (active.paddingPx !== draft.paddingPx) pairs.push(["terminalPaddingPx", String(draft.paddingPx)]);
    if (Math.abs(active.cellHeight - draft.cellHeight) > 1e-6) pairs.push(["terminalCellHeightScale", draft.cellHeight.toFixed(2)]);
    if (Math.abs(active.cellWidth - draft.cellWidth) > 1e-6) pairs.push(["terminalCellWidthScale", draft.cellWidth.toFixed(2)]);
    if (active.shaping !== draft.shaping) pairs.push(["terminalShaping", String(draft.shaping)]);
    if (active.boldBright !== draft.boldBright) pairs.push(["terminalBoldIsBright", String(draft.boldBright)]);
    if (perMonitor) pairs.push(["terminalFontPerMonitor", "true"]);

    if (!pairs.length) {
      return "super-desktop settings list | rg terminal";
    }
    var first = pairs[0];
    if (pairs.length === 1) {
      return "super-desktop settings set " + first[0] + " --value '" + first[1] + "'";
    }
    return "super-desktop settings set " + first[0] + " --value '" + first[1] + "'  # +" + (pairs.length - 1) + " more keys";
  }

  function initWorkbench() {
    var bodyCur = document.getElementById("wb-body-current");
    var bodyAfter = document.getElementById("wb-body-after");
    var cardCur = document.getElementById("wb-card-current");
    var cardAfter = document.getElementById("wb-card-after");
    var wrapAfter = document.getElementById("wb-wrap-after");
    var titleAfter = document.getElementById("wb-title-after");
    var metaCur = document.getElementById("wb-meta-current");
    var metaAfter = document.getElementById("wb-meta-after");
    var snapReadout = document.getElementById("wb-snap-readout");
    var pixelViz = document.getElementById("wb-pixel-viz");
    var snapBtn = document.getElementById("wb-snap-btn");
    var pendingSummary = document.getElementById("wb-pending-summary");
    var discardBtn = document.getElementById("wb-discard-btn");
    var applyBtn = document.getElementById("wb-apply-btn");
    var cliCode = document.getElementById("cmd-typo-cli");
    var famSelect = document.getElementById("wb-family");
    var fbSelect = document.getElementById("wb-fallback");
    var perMonSwitch = document.getElementById("wb-per-monitor-switch");
    var monPills = document.getElementById("wb-monitor-pills");
    if (!bodyCur || !bodyAfter || !applyBtn) return;

    var active = defaultConfig();
    var draft = cloneConfig(active);
    var viewMode = "card";
    var scale = 1.25;
    var perMonitor = false;
    var monitorKey = "oled_4k";
    var monitorProfiles = {
      oled_4k: cloneConfig(applyPreset(defaultConfig(), "qd_oled")),
      laptop_2x: (function () {
        var c = applyPreset(defaultConfig(), "retina_4k");
        c.fontSize = 11.0;
        return c;
      })(),
      ips_1x: applyPreset(defaultConfig(), "ips_lcd")
    };

    var ALL_DIFF_IDS = [
      "diff-wb-family", "diff-wb-fallback", "diff-wb-size", "diff-wb-expanded",
      "diff-wb-weight", "diff-wb-wght", "diff-wb-hint", "diff-wb-aa",
      "diff-wb-contrast", "diff-wb-metrics", "diff-wb-cursor", "diff-wb-padding",
      "diff-wb-line", "diff-wb-width", "diff-wb-shaping", "diff-wb-bright"
    ];

    function setVal(id, text) {
      var el = document.getElementById(id);
      if (el) el.textContent = text;
    }

    function findNearestSnappedPt(fromPt, s, cellH, hintMetrics) {
      if (!hintMetrics) return null;
      var best = null;
      var bestDist = Infinity;
      for (var cand = 8.0; cand <= 16.01; cand += 0.5) {
        var rounded = Math.round(cand * 10) / 10;
        var cell = computePhysicalCell(rounded, s, cellH, true);
        if (cell.snapped) {
          var dist = Math.abs(rounded - fromPt);
          if (dist < bestDist) {
            bestDist = dist;
            best = rounded;
          }
        }
      }
      return best;
    }

    function renderPixelViz(snap) {
      if (!pixelViz) return;
      var cols = "";
      for (var x = 8; x <= 108; x += 10) {
        cols += '<line x1="' + x + '" y1="2" x2="' + x + '" y2="24" stroke="rgba(255,255,255,0.14)" stroke-width="1"/>';
      }
      var stemColor = snap.snapped ? "#8ad8a3" : "#ebc684";
      var halo = snap.snapped ? "" : ' stroke="rgba(235,198,132,0.38)" stroke-width="3"';
      var offset = snap.snapped ? 0 : Math.max(2, Math.min(5, Math.round(snap.err * 10)));
      var stems = "";
      [18, 48, 78].forEach(function (base) {
        var sx = base + offset;
        stems += '<rect x="' + sx + '" y="4" width="10" height="18" rx="1.5" fill="' + stemColor + '"' + halo + '/>';
      });
      pixelViz.innerHTML =
        '<svg viewBox="0 0 116 26" width="116" height="26" xmlns="http://www.w3.org/2000/svg">' +
        cols + stems +
        "</svg>";
    }

    function render() {
      applyPreviewStyle(bodyCur, cardCur, active, viewMode, scale);
      applyPreviewStyle(bodyAfter, cardAfter, draft, viewMode, scale);

      var shownCurPt = viewMode === "expanded" ? (active.expandedSize !== null ? active.expandedSize : active.fontSize + 1.0) : active.fontSize;
      var shownDraftPt = viewMode === "expanded" ? (draft.expandedSize !== null ? draft.expandedSize : draft.fontSize + 1.0) : draft.fontSize;
      if (metaCur) metaCur.textContent = shownCurPt.toFixed(1) + " pt · " + HINT_LABELS[active.hintStyle] + " · " + AA_LABELS[active.antialias];
      if (metaAfter) metaAfter.textContent = shownDraftPt.toFixed(1) + " pt · " + HINT_LABELS[draft.hintStyle] + " · " + AA_LABELS[draft.antialias];

      if (famSelect) famSelect.value = draft.fontFamily || "";
      if (fbSelect) fbSelect.value = draft.fallbackFontFamily || "";

      setVal("wb-val-size", draft.fontSize.toFixed(1) + " pt");
      setVal("wb-val-expanded", draft.expandedSize === null ? "Auto (" + Math.min(32.0, draft.fontSize + 1.0).toFixed(1) + " pt)" : draft.expandedSize.toFixed(1) + " pt");
      setVal("wb-val-wght", draft.wght === null ? "Off" : "wght " + draft.wght);
      setVal("wb-val-padding", draft.paddingPx + " px");
      setVal("wb-val-line", draft.cellHeight.toFixed(2) + "×");
      setVal("wb-val-width", draft.cellWidth.toFixed(2) + "×");

      document.querySelectorAll("[data-wb-set]").forEach(function (btn) {
        var parts = btn.dataset.wbSet.split(":");
        btn.setAttribute("aria-pressed", String(draft[parts[0]] === parts[1]));
      });
      document.querySelectorAll("[data-wb-toggle]").forEach(function (sw) {
        sw.setAttribute("aria-checked", String(Boolean(draft[sw.dataset.wbToggle])));
      });
      document.querySelectorAll("[data-wb-view]").forEach(function (btn) {
        btn.setAttribute("aria-pressed", String(btn.dataset.wbView === viewMode));
      });
      document.querySelectorAll("[data-wb-scale]").forEach(function (btn) {
        btn.setAttribute("aria-pressed", String(Math.abs(Number(btn.dataset.wbScale) - scale) < 1e-4));
      });

      var activePt = viewMode === "expanded"
        ? (draft.expandedSize !== null ? draft.expandedSize : Math.min(32.0, draft.fontSize + 1.0))
        : draft.fontSize;
      var snap = computePhysicalCell(activePt, scale, draft.cellHeight, draft.hintMetrics);
      if (snapReadout) {
        snapReadout.classList.toggle("is-snapped", snap.snapped);
        snapReadout.classList.toggle("is-fractional", !snap.snapped);
        var stateLabel = !draft.hintMetrics
          ? " (unhinted float)"
          : (snap.snapped ? " — Snapped &#10003;" : " (fractional)");
        snapReadout.innerHTML =
          "Scale " + scale + "× · cell " + snap.logical.toFixed(draft.hintMetrics ? 0 : 2) + " logical px × " + scale + " = <strong>" +
          snap.phys.toFixed(2) + " px" + stateLabel + "</strong>";
      }
      renderPixelViz(snap);

      if (snapBtn) {
        var nearestPt = findNearestSnappedPt(draft.fontSize, scale, draft.cellHeight, draft.hintMetrics);
        if (!draft.hintMetrics) {
          snapBtn.disabled = false;
          snapBtn.classList.add("primary");
          snapBtn.textContent = "Enable Grid Snap";
        } else if (snap.snapped || nearestPt === null || Math.abs(nearestPt - draft.fontSize) < 1e-6) {
          snapBtn.disabled = true;
          snapBtn.classList.remove("primary");
          snapBtn.textContent = "Snapped ✓";
        } else {
          snapBtn.disabled = false;
          snapBtn.classList.add("primary");
          snapBtn.textContent = "Snap size → " + nearestPt.toFixed(1) + " pt";
        }
      }

      ALL_DIFF_IDS.forEach(function (id) {
        var el = document.getElementById(id);
        if (el) { el.hidden = true; el.textContent = ""; }
      });

      var diffs = computeDiffs(active, draft);
      diffs.forEach(function (entry) {
        var chip = document.getElementById(entry[3]);
        if (chip) {
          chip.textContent = entry[1] + " → " + entry[2];
          chip.hidden = false;
        }
      });

      var hasChanges = diffs.length > 0;
      applyBtn.disabled = !hasChanges;
      applyBtn.classList.toggle("primary", hasChanges);
      discardBtn.disabled = !hasChanges;
      if (wrapAfter) wrapAfter.classList.toggle("has-changes", hasChanges);
      if (titleAfter) titleAfter.textContent = hasChanges ? "After changes" : "After changes (unchanged)";
      if (pendingSummary) {
        if (hasChanges) {
          var previewText = diffs.slice(0, 3).map(function (d) { return d[0] + ": " + d[1] + " → " + d[2]; }).join(" · ");
          var extra = diffs.length > 3 ? " (+" + (diffs.length - 3) + " more)" : "";
          pendingSummary.textContent = diffs.length + " pending: " + previewText + extra;
        } else {
          pendingSummary.textContent = "No pending changes — edit any control below to preview diffs before applying.";
        }
      }
      if (cliCode) cliCode.textContent = buildCliText(active, draft, perMonitor);
    }

    document.querySelectorAll("[data-wb-preset]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        draft = applyPreset(draft, btn.dataset.wbPreset);
        render();
      });
    });

    document.querySelectorAll("[data-wb-set]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var parts = btn.dataset.wbSet.split(":");
        draft[parts[0]] = parts[1];
        render();
      });
    });

    document.querySelectorAll("[data-wb-toggle]").forEach(function (sw) {
      sw.addEventListener("click", function () {
        var key = sw.dataset.wbToggle;
        draft[key] = !draft[key];
        render();
      });
    });

    document.querySelectorAll("[data-step]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var parts = btn.dataset.step.split(":");
        var key = parts[0];
        var delta = Number(parts[1]);
        if (key === "fontSize") {
          draft.fontSize = Math.round(Math.max(6.0, Math.min(24.0, draft.fontSize + delta)) * 10) / 10;
        } else if (key === "expandedSize") {
          var base = draft.expandedSize !== null ? draft.expandedSize : Math.min(24.0, draft.fontSize + 1.0);
          draft.expandedSize = Math.round(Math.max(6.0, Math.min(24.0, base + delta)) * 10) / 10;
        } else if (key === "wght") {
          var cur = draft.wght !== null ? draft.wght : (delta > 0 ? 425 : 450);
          draft.wght = Math.max(300, Math.min(700, cur + delta));
        } else if (key === "paddingPx") {
          draft.paddingPx = Math.max(0, Math.min(24, draft.paddingPx + delta));
        } else if (key === "cellHeight") {
          draft.cellHeight = Math.round(Math.max(1.0, Math.min(1.5, draft.cellHeight + delta)) * 100) / 100;
        } else if (key === "cellWidth") {
          draft.cellWidth = Math.round(Math.max(0.85, Math.min(1.3, draft.cellWidth + delta)) * 100) / 100;
        }
        render();
      });
    });

    document.querySelectorAll("[data-reset]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var key = btn.dataset.reset;
        if (key === "fontSize") draft.fontSize = 10.0;
        else if (key === "expandedSize") draft.expandedSize = null;
        else if (key === "wght") draft.wght = null;
        else if (key === "paddingPx") draft.paddingPx = 2;
        render();
      });
    });

    if (famSelect) {
      famSelect.addEventListener("change", function () {
        draft.fontFamily = famSelect.value;
        render();
      });
    }
    if (fbSelect) {
      fbSelect.addEventListener("change", function () {
        draft.fallbackFontFamily = fbSelect.value;
        render();
      });
    }

    document.querySelectorAll("[data-wb-view]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        viewMode = btn.dataset.wbView;
        render();
      });
    });

    document.querySelectorAll("[data-wb-scale]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        scale = Number(btn.dataset.wbScale);
        render();
      });
    });

    if (snapBtn) {
      snapBtn.addEventListener("click", function () {
        if (!draft.hintMetrics) {
          draft.hintMetrics = true;
          render();
          return;
        }
        var best = findNearestSnappedPt(draft.fontSize, scale, draft.cellHeight, true);
        if (best !== null) {
          draft.fontSize = best;
          render();
        }
      });
    }

    if (discardBtn) {
      discardBtn.addEventListener("click", function () {
        draft = cloneConfig(active);
        render();
      });
    }

    applyBtn.addEventListener("click", function () {
      if (computeDiffs(active, draft).length === 0) return;
      active = cloneConfig(draft);
      if (perMonitor) monitorProfiles[monitorKey] = cloneConfig(active);
      render();
    });

    if (perMonSwitch && monPills) {
      perMonSwitch.addEventListener("click", function () {
        perMonitor = !perMonitor;
        perMonSwitch.setAttribute("aria-checked", String(perMonitor));
        monPills.hidden = !perMonitor;
        if (perMonitor && monitorProfiles[monitorKey]) {
          active = cloneConfig(monitorProfiles[monitorKey]);
          draft = cloneConfig(active);
        }
        render();
      });
      monPills.querySelectorAll("[data-wb-monitor]").forEach(function (btn) {
        btn.addEventListener("click", function () {
          monitorKey = btn.dataset.wbMonitor;
          scale = monitorKey === "laptop_2x" ? 2.0 : (monitorKey === "ips_1x" ? 1.0 : 1.25);
          monPills.querySelectorAll("[data-wb-monitor]").forEach(function (b) {
            b.setAttribute("aria-pressed", String(b === btn));
          });
          if (monitorProfiles[monitorKey]) {
            active = cloneConfig(monitorProfiles[monitorKey]);
            draft = cloneConfig(active);
          }
          render();
        });
      });
    }

    window.__sdLoadTypographyDraft = function (nextCfg) {
      draft = Object.assign(cloneConfig(draft), nextCfg);
      render();
    };

    render();
  }

  function initEyeTest() {
    var activeView = document.getElementById("wiz-active-view");
    var doneView = document.getElementById("wiz-done-view");
    var titleEl = document.getElementById("wiz-step-title");
    var progressEl = document.getElementById("wiz-progress");
    var tagA = document.getElementById("wiz-tag-a");
    var tagB = document.getElementById("wiz-tag-b");
    var bodyA = document.getElementById("wiz-body-a");
    var bodyB = document.getElementById("wiz-body-b");
    var pickA = document.getElementById("wiz-pick-a");
    var pickB = document.getElementById("wiz-pick-b");
    var pickC = document.getElementById("wiz-pick-c");
    var backBtn = document.getElementById("wiz-back");
    var resetBtn = document.getElementById("wiz-reset");
    var resultText = document.getElementById("wiz-result-text");
    var loadBtn = document.getElementById("wiz-load-wb");
    var restartDone = document.getElementById("wiz-restart-done");
    if (!activeView || !bodyA || !bodyB) return;

    var STEPS = [
      {
        title: "A/B Eye Test · Step 1 of 3 — Hinting & Pixel Grid",
        tagA: "Slight Hint · Pixel Grid On",
        tagB: "Full Hint · Sharpest Grid",
        labelA: "Prefer A — Slight Hint (balanced)",
        labelB: "Prefer B — Full Hint (sharpest grid)",
        labelC: "Use Unhinted (2× Retina)",
        patchA: { hintStyle: "slight", hintMetrics: true, shaping: true },
        patchB: { hintStyle: "full", hintMetrics: true, shaping: true },
        patchC: { hintStyle: "none", hintMetrics: false, shaping: true }
      },
      {
        title: "A/B Eye Test · Step 2 of 3 — Subpixel Layout & Fringing",
        tagA: "Grayscale (OLED / 4K)",
        tagB: "Subpixel RGB (IPS LCD)",
        labelA: "Prefer A — Grayscale (zero fringing)",
        labelB: "Prefer B — Subpixel RGB (IPS clarity)",
        labelC: null,
        patchA: { antialias: "gray" },
        patchB: { antialias: "subpixel-rgb" },
        patchC: null
      },
      {
        title: "A/B Eye Test · Step 3 of 3 — Stroke Weight & OLED Contrast",
        tagA: "Crisp 100% · Regular",
        tagB: "Soft OLED · Medium · Blink Off",
        labelA: "Prefer A — Crisp 100% Regular",
        labelB: "Prefer B — Soft OLED Medium (low glare)",
        labelC: null,
        patchA: { contrast: "crisp", fontWeight: "regular", cursorBlink: "system" },
        patchB: { contrast: "soft-oled", fontWeight: "medium", cursorBlink: "off" },
        patchC: null
      }
    ];

    var stepIdx = 0;
    var history = [defaultConfig()];

    function renderStep() {
      var cur = history[history.length - 1];
      if (stepIdx >= STEPS.length) {
        activeView.hidden = true;
        doneView.hidden = false;
        if (resultText) {
          resultText.textContent =
            "Recommended profile: Hinting " + HINT_LABELS[cur.hintStyle] +
            " · " + AA_LABELS[cur.antialias] +
            " · " + WEIGHT_LABELS[cur.fontWeight] +
            " · " + CONTRAST_LABELS[cur.contrast] +
            " · Cursor blink " + CURSOR_BLINK_LABELS[cur.cursorBlink] + ".";
        }
        return;
      }

      activeView.hidden = false;
      doneView.hidden = true;
      var spec = STEPS[stepIdx];
      var cfgA = Object.assign(cloneConfig(cur), spec.patchA);
      var cfgB = Object.assign(cloneConfig(cur), spec.patchB);

      if (titleEl) titleEl.textContent = spec.title;
      if (progressEl) progressEl.textContent = "Step " + (stepIdx + 1) + " of " + STEPS.length;
      if (tagA) tagA.textContent = spec.tagA;
      if (tagB) tagB.textContent = spec.tagB;
      if (pickA) pickA.textContent = spec.labelA;
      if (pickB) pickB.textContent = spec.labelB;
      if (pickC) {
        pickC.hidden = !spec.labelC;
        if (spec.labelC) pickC.textContent = spec.labelC;
      }
      if (backBtn) backBtn.disabled = stepIdx === 0;

      applyPreviewStyle(bodyA, bodyA.parentElement, cfgA, "card", 1.0);
      applyPreviewStyle(bodyB, bodyB.parentElement, cfgB, "card", 1.0);
    }

    function advance(patch) {
      if (stepIdx >= STEPS.length || !patch) return;
      var next = Object.assign(cloneConfig(history[history.length - 1]), patch);
      history.push(next);
      stepIdx += 1;
      renderStep();
    }

    if (pickA) pickA.addEventListener("click", function () { advance(STEPS[stepIdx].patchA); });
    if (pickB) pickB.addEventListener("click", function () { advance(STEPS[stepIdx].patchB); });
    if (pickC) pickC.addEventListener("click", function () { advance(STEPS[stepIdx].patchC); });
    if (backBtn) {
      backBtn.addEventListener("click", function () {
        if (stepIdx === 0) return;
        history.pop();
        stepIdx -= 1;
        renderStep();
      });
    }
    function reset() {
      stepIdx = 0;
      history = [defaultConfig()];
      renderStep();
    }
    if (resetBtn) resetBtn.addEventListener("click", reset);
    if (restartDone) restartDone.addEventListener("click", reset);
    if (loadBtn) {
      loadBtn.addEventListener("click", function () {
        var picked = history[history.length - 1];
        if (typeof window.__sdLoadTypographyDraft === "function") {
          window.__sdLoadTypographyDraft(picked);
        }
        var wbTab = document.getElementById("tab-typo-workbench");
        if (wbTab) wbTab.click();
      });
    }

    renderStep();
  }

  document.addEventListener("DOMContentLoaded", function () {
    initChrome();
    initSplitCompare();
    initWorkbench();
    initEyeTest();
  });
})();
