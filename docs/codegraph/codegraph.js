(function () {
  "use strict";

  // Theme toggle synced with the main site.
  var toggle = document.getElementById("mode-toggle");
  if (toggle) {
    toggle.addEventListener("click", function () {
      var next = document.documentElement.dataset.mode === "light" ? "dark" : "light";
      document.documentElement.dataset.mode = next;
      try {
        localStorage.setItem("sd-site-mode", next);
      } catch (e) {}
    });
  }

  // Interactive 5-tool explorer tabs.
  var tabs = Array.prototype.slice.call(document.querySelectorAll('[role="tab"]'));
  function activate(tab) {
    tabs.forEach(function (t) {
      var on = t === tab;
      t.setAttribute("aria-selected", String(on));
      t.tabIndex = on ? 0 : -1;
      var panel = document.getElementById(t.getAttribute("aria-controls"));
      if (panel) panel.hidden = !on;
    });
  }
  tabs.forEach(function (tab, idx) {
    tab.addEventListener("click", function () {
      activate(tab);
    });
    tab.addEventListener("keydown", function (e) {
      if (e.key === "ArrowRight") {
        e.preventDefault();
        var next = tabs[(idx + 1) % tabs.length];
        activate(next);
        next.focus();
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        var prev = tabs[(idx - 1 + tabs.length) % tabs.length];
        activate(prev);
        prev.focus();
      }
    });
  });

  // Live Savings Estimator grounded on observed 87% reduction rate.
  var queriesInput = document.getElementById("est-queries");
  var avoidedInput = document.getElementById("est-avoided");
  var priceInput = document.getElementById("est-price");
  var queriesVal = document.getElementById("est-queries-val");
  var avoidedVal = document.getElementById("est-avoided-val");
  var priceVal = document.getElementById("est-price-val");
  var outDaily = document.getElementById("est-out-daily");
  var outMonthly = document.getElementById("est-out-monthly");
  var outCost = document.getElementById("est-out-cost");
  var REDUCTION = 0.87;

  function fmtTokens(n) {
    if (n >= 1000000) return "~" + (n / 1000000).toFixed(1) + "M";
    if (n >= 1000) return "~" + (n / 1000).toFixed(1) + "k";
    return String(Math.round(n));
  }

  function updateEstimator() {
    if (!queriesInput || !avoidedInput || !priceInput) return;
    var q = Number(queriesInput.value);
    var avgAvoided = Number(avoidedInput.value) * 1000;
    var pricePerM = Number(priceInput.value);
    var dailySaved = q * avgAvoided * REDUCTION;
    var monthlySaved = dailySaved * 22;
    var monthlyCost = (monthlySaved / 1000000) * pricePerM;

    if (queriesVal) queriesVal.textContent = q + " / day";
    if (avoidedVal) avoidedVal.textContent = (avgAvoided / 1000).toFixed(0) + "k tokens";
    if (priceVal) priceVal.textContent = "$" + pricePerM.toFixed(0) + " / 1M";
    if (outDaily) outDaily.textContent = fmtTokens(dailySaved);
    if (outMonthly) outMonthly.textContent = fmtTokens(monthlySaved);
    if (outCost) outCost.textContent = "$" + monthlyCost.toFixed(2);
  }

  if (queriesInput && avoidedInput && priceInput) {
    queriesInput.addEventListener("input", updateEstimator);
    avoidedInput.addEventListener("input", updateEstimator);
    priceInput.addEventListener("input", updateEstimator);
    updateEstimator();
  }

  // Copy buttons for CLI commands.
  document.querySelectorAll("[data-copy]").forEach(function (btn) {
    btn.addEventListener("click", function () {
      var target = document.getElementById(btn.getAttribute("data-copy"));
      if (!target || !navigator.clipboard) return;
      navigator.clipboard.writeText(target.textContent.trim()).then(function () {
        var orig = btn.textContent;
        btn.textContent = "Copied";
        setTimeout(function () {
          btn.textContent = orig;
        }, 1400);
      });
    });
  });
})();
