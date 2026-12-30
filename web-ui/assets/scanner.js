(() => {
  const STARTER_LIST = [
    "# Public DNS Starter List",
    "1.1.1.1:53",
    "1.0.0.1:53",
    "8.8.8.8:53",
    "8.8.4.4:53",
    "9.9.9.9:53",
    "149.112.112.112:53",
    "94.140.14.14:53",
    "208.67.222.222:53",
  ].join("\n");

  const STATUS_LABELS = {
    healthy: "Healthy",
    hijacked: "Hijacked",
    tunnel_failed: "Tunnel Failed",
    refused: "Refused",
    timeout: "Timeout",
    error: "Error",
  };

  function initResolverScanner() {
    const scanBtn = document.getElementById("btn-scan-resolvers");
    const stopBtn = document.getElementById("btn-stop-scan");
    const starterBtn = document.getElementById("btn-load-starter");
    const applyBtn = document.getElementById("btn-apply-healthy");
    const scannerInput = document.getElementById("scanner-resolvers-input");
    const profileResolversBox = document.getElementById("profile-resolvers");
    const domainBox = document.getElementById("profile-domain");
    const domainBadge = document.getElementById("scanner-domain-badge");
    const progressWrap = document.getElementById("scan-progress-wrap");
    const progressBar = document.getElementById("scan-progress-bar");
    const progressFill = document.getElementById("scan-progress-fill");
    const progressEl = document.getElementById("scan-progress");
    const scannerNotice = document.getElementById("scanner-notice");
    const emptyState = document.getElementById("scan-empty-state");
    const resultsWrap = document.getElementById("scan-results-wrap");
    const summaryEl = document.getElementById("scan-results-summary");
    const tbody = document.getElementById("scan-results-body");
    const settingsNotice = document.getElementById("settings-notice");
    if (!scanBtn || !stopBtn || !tbody || !scannerInput) return;

    let latestResults = [];
    let runningScanId = 0;
    let lastSyncedValue = "";

    function setScannerNotice(msg, tone) {
      if (!scannerNotice) return;
      scannerNotice.textContent = msg;
      if (tone) scannerNotice.setAttribute("data-tone", tone);
      else scannerNotice.removeAttribute("data-tone");
    }

    function syncFromProfile() {
      const domain = domainBox ? domainBox.value.trim() : "";
      if (domainBadge) {
        domainBadge.textContent = domain
          ? "Tunnel: " + domain
          : "No tunnel domain (basic DNS probe)";
        domainBadge.classList.toggle("has-domain", Boolean(domain));
      }
      if (profileResolversBox) {
        const profileVal = profileResolversBox.value.trim();
        const curVal = scannerInput.value.trim();
        if (profileVal && (!curVal || curVal === lastSyncedValue)) {
          scannerInput.value = profileVal;
          lastSyncedValue = profileVal;
        }
      }
    }

    function setRunning(running) {
      scanBtn.disabled = running;
      stopBtn.hidden = !running;
    }

    function updateProgress(data) {
      if (!data || !data.total) {
        if (progressWrap) progressWrap.hidden = true;
        return;
      }
      if (progressWrap) progressWrap.hidden = false;
      const pct = Math.min(100, Math.round((data.tested / data.total) * 100));
      if (progressFill) progressFill.style.width = pct + "%";
      if (progressBar) progressBar.setAttribute("aria-valuenow", String(pct));
      let msg = "Tested " + data.tested + " / " + data.total + " \u00b7 Healthy " + data.healthy;
      if (data.cancelled) msg += " (stopped)";
      if (data.truncated > 0) msg += " \u00b7 " + data.truncated + " truncated";
      if (progressEl) progressEl.textContent = msg;
    }

    function renderResults(snap) {
      latestResults = Array.isArray(snap.results) ? snap.results : [];
      tbody.innerHTML = "";
      latestResults.forEach((item) => {
        const tr = document.createElement("tr");

        const tdEndpoint = document.createElement("td");
        tdEndpoint.textContent = item.endpoint || "";
        tr.appendChild(tdEndpoint);

        const tdStatus = document.createElement("td");
        const badge = document.createElement("span");
        badge.className = "scan-badge";
        badge.setAttribute("data-status", item.status || "error");
        let label = STATUS_LABELS[item.status] || item.status || "Error";
        if (item.hijacked && item.spoofed_ip) {
          label += " (" + item.spoofed_ip + ")";
        }
        badge.textContent = label;
        if (item.detail) badge.title = item.detail;
        tdStatus.appendChild(badge);
        tr.appendChild(tdStatus);

        const tdRtt = document.createElement("td");
        tdRtt.textContent =
          item.avg_rtt_ms !== null && item.avg_rtt_ms !== undefined
            ? item.avg_rtt_ms.toFixed(1) + " ms"
            : "\u2014";
        tr.appendChild(tdRtt);

        const tdLoss = document.createElement("td");
        tdLoss.textContent =
          item.loss_percent !== null && item.loss_percent !== undefined
            ? Math.round(item.loss_percent) + "%"
            : "100%";
        tr.appendChild(tdLoss);

        tbody.appendChild(tr);
      });

      const healthyCount = latestResults.filter((r) => r.status === "healthy" && !r.hijacked).length;
      applyBtn.disabled = healthyCount === 0;
      const hasRows = latestResults.length > 0;
      if (emptyState) emptyState.hidden = hasRows || Boolean(snap.running);
      if (resultsWrap) resultsWrap.hidden = !hasRows;
      if (summaryEl) {
        summaryEl.textContent =
          snap.total > 0 || hasRows
            ? latestResults.length + " tested \u00b7 " + healthyCount + " healthy"
            : "";
      }
      updateProgress(snap);
      setRunning(Boolean(snap.running));
    }

    starterBtn.addEventListener("click", () => {
      if (!scannerInput.value.trim()) {
        scannerInput.value = STARTER_LIST;
        setScannerNotice("Loaded starter public DNS list.", "");
      } else {
        setScannerNotice("Clear the resolver list first to load the starter list.", "");
      }
    });

    applyBtn.addEventListener("click", () => {
      const healthy = latestResults
        .filter((r) => r.status === "healthy" && !r.hijacked)
        .map((r) => r.endpoint);
      if (!healthy.length || !profileResolversBox) return;
      profileResolversBox.value = healthy.join("\n");
      lastSyncedValue = profileResolversBox.value;
      const msg = "Applied " + healthy.length + " healthy resolver(s) to profile. Click Save Profile to persist.";
      setScannerNotice(msg, "ok");
      if (settingsNotice) {
        settingsNotice.textContent = msg;
        settingsNotice.setAttribute("data-tone", "ok");
      }
    });

    scanBtn.addEventListener("click", async () => {
      const raw = scannerInput.value.trim();
      if (!raw) {
        setScannerNotice("Add resolvers or click Load Starter List first.", "err");
        return;
      }
      const tunnelDomain = domainBox ? domainBox.value.trim() : "";
      setScannerNotice("", "");
      setRunning(true);
      updateProgress({ tested: 0, total: 1, healthy: 0, truncated: 0 });
      if (progressEl) progressEl.textContent = "Starting scan...";
      const res = await fetch("/api/resolvers/scan", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          resolvers_raw: raw,
          tunnel_domain: tunnelDomain || null,
        }),
      });
      if (!res.ok) {
        setRunning(false);
        let errMsg = "HTTP " + res.status;
        try {
          const text = await res.text();
          if (text) {
            const parsed = JSON.parse(text);
            errMsg = parsed.message || text;
          }
        } catch (_) {}
        setScannerNotice("Scan failed: " + errMsg, "err");
        if (progressWrap) progressWrap.hidden = true;
        return;
      }
      const started = await res.json();
      runningScanId = started.scan_id;
      updateProgress({
        tested: 0,
        total: started.total,
        healthy: 0,
        truncated: started.truncated,
      });
      if (emptyState) emptyState.hidden = true;
    });

    stopBtn.addEventListener("click", async () => {
      stopBtn.disabled = true;
      try {
        const res = await fetch("/api/resolvers/scan/cancel", {
          method: "POST",
          credentials: "same-origin",
        });
        if (res.ok) renderResults(await res.json());
      } finally {
        stopBtn.disabled = false;
      }
    });

    if (domainBox) domainBox.addEventListener("input", syncFromProfile);
    document.addEventListener("mewser:settings-tab", (ev) => {
      if (ev.detail && ev.detail.tab === "scanner") syncFromProfile();
    });
    document.addEventListener("mewser:profile-loaded", syncFromProfile);

    document.addEventListener("mewser:scan-progress", (ev) => {
      const d = ev.detail;
      if (!d || (runningScanId && d.scan_id < runningScanId)) return;
      runningScanId = d.scan_id;
      setRunning(Boolean(d.running));
      updateProgress(d);
    });

    document.addEventListener("mewser:scan-done", (ev) => {
      const snap = ev.detail;
      if (!snap || (runningScanId && snap.scan_id < runningScanId)) return;
      runningScanId = snap.scan_id;
      renderResults(snap);
    });

    syncFromProfile();
    fetch("/api/resolvers/scan/status", { credentials: "same-origin" })
      .then((r) => (r.ok ? r.json() : null))
      .then((snap) => {
        if (snap && (snap.total > 0 || snap.running)) {
          runningScanId = snap.scan_id;
          renderResults(snap);
        }
      })
      .catch(() => {});
  }

  document.addEventListener("DOMContentLoaded", initResolverScanner);
})();
