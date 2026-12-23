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
    const resolversBox = document.getElementById("profile-resolvers");
    const domainBox = document.getElementById("profile-domain");
    const progressEl = document.getElementById("scan-progress");
    const drawer = document.getElementById("scan-results-drawer");
    const summaryEl = document.getElementById("scan-results-summary");
    const tbody = document.getElementById("scan-results-body");
    const noticeEl = document.getElementById("settings-notice");
    if (!scanBtn || !stopBtn || !tbody || !resolversBox) return;

    let latestResults = [];
    let runningScanId = 0;

    function setRunning(running) {
      scanBtn.disabled = running;
      stopBtn.hidden = !running;
    }

    function updateProgressText(data) {
      if (!data || !data.total) {
        progressEl.textContent = "";
        return;
      }
      let msg = "Tested " + data.tested + " / " + data.total + " \u00b7 Healthy " + data.healthy;
      if (data.cancelled) msg += " (stopped)";
      if (data.truncated > 0) msg += " \u00b7 " + data.truncated + " truncated";
      progressEl.textContent = msg;
    }

    function renderResults(snap, openDrawer) {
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
      if (snap.total > 0 || latestResults.length > 0) {
        drawer.hidden = false;
        summaryEl.textContent =
          "Scan Results (" + latestResults.length + " tested, " + healthyCount + " healthy)";
        if (openDrawer) drawer.open = true;
      } else {
        drawer.hidden = true;
      }
      updateProgressText(snap);
      setRunning(Boolean(snap.running));
    }

    starterBtn.addEventListener("click", () => {
      if (!resolversBox.value.trim()) {
        resolversBox.value = STARTER_LIST;
      } else {
        progressEl.textContent = "Resolvers box is not empty; clear it first to load starter list.";
      }
    });

    applyBtn.addEventListener("click", () => {
      const healthy = latestResults
        .filter((r) => r.status === "healthy" && !r.hijacked)
        .map((r) => r.endpoint);
      if (!healthy.length) return;
      resolversBox.value = healthy.join("\n");
      if (noticeEl) {
        noticeEl.textContent =
          "Applied " + healthy.length + " healthy resolver(s). Click Save Profile to persist.";
      }
    });

    scanBtn.addEventListener("click", async () => {
      const raw = resolversBox.value.trim();
      if (!raw) {
        progressEl.textContent = "Add resolvers or click Load Starter List first.";
        return;
      }
      const tunnelDomain = domainBox ? domainBox.value.trim() : "";
      setRunning(true);
      progressEl.textContent = "Starting scan...";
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
        progressEl.textContent = "Scan failed: " + (await res.text());
        return;
      }
      const started = await res.json();
      runningScanId = started.scan_id;
      updateProgressText({
        tested: 0,
        total: started.total,
        healthy: 0,
        truncated: started.truncated,
      });
      drawer.hidden = false;
      drawer.open = true;
    });

    stopBtn.addEventListener("click", async () => {
      stopBtn.disabled = true;
      try {
        const res = await fetch("/api/resolvers/scan/cancel", {
          method: "POST",
          credentials: "same-origin",
        });
        if (res.ok) renderResults(await res.json(), true);
      } finally {
        stopBtn.disabled = false;
      }
    });

    document.addEventListener("mewser:scan-progress", (ev) => {
      const d = ev.detail;
      if (!d || (runningScanId && d.scan_id < runningScanId)) return;
      runningScanId = d.scan_id;
      setRunning(Boolean(d.running));
      updateProgressText(d);
    });

    document.addEventListener("mewser:scan-done", (ev) => {
      const snap = ev.detail;
      if (!snap || (runningScanId && snap.scan_id < runningScanId)) return;
      runningScanId = snap.scan_id;
      renderResults(snap, true);
    });

    fetch("/api/resolvers/scan/status", { credentials: "same-origin" })
      .then((r) => (r.ok ? r.json() : null))
      .then((snap) => {
        if (snap && (snap.total > 0 || snap.running)) {
          runningScanId = snap.scan_id;
          renderResults(snap, false);
        }
      })
      .catch(() => {});
  }

  document.addEventListener("DOMContentLoaded", initResolverScanner);
})();
