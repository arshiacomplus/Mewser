(() => {
  const THEME_KEY = "mewser.theme";
  const FONT_KEY = "mewser.readerSize";
  const MIN_SIZE = 0.85;
  const MAX_SIZE = 1.6;
  const STEP_SIZE = 0.1;

  function applyTheme(theme) {
    if (theme === "dark" || theme === "light") {
      document.documentElement.setAttribute("data-theme", theme);
    } else {
      document.documentElement.removeAttribute("data-theme");
    }
  }

  function currentTheme() {
    const attr = document.documentElement.getAttribute("data-theme");
    if (attr) return attr;
    return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches
      ? "dark"
      : "light";
  }

  function applyReaderSize(size) {
    const clamped = Math.min(MAX_SIZE, Math.max(MIN_SIZE, size));
    document.documentElement.style.setProperty("--reader-size", clamped.toFixed(2) + "rem");
    try {
      localStorage.setItem(FONT_KEY, String(clamped));
    } catch (_) {}
  }

  function readReaderSize() {
    try {
      const saved = parseFloat(localStorage.getItem(FONT_KEY) || "");
      if (!Number.isNaN(saved)) return saved;
    } catch (_) {}
    return 1.05;
  }

  try {
    applyTheme(localStorage.getItem(THEME_KEY));
  } catch (_) {}
  applyReaderSize(readReaderSize());

  function formatTunnelState(raw) {
    if (typeof raw === "string") {
      const key = raw.toLowerCase();
      if (key === "disconnected") return { key, short: "Offline", label: "Disconnected" };
      if (key === "starting") return { key, short: "Connecting...", label: "Starting" };
      if (key === "stopping") return { key, short: "Stopping...", label: "Stopping" };
      return { key, short: raw, label: raw };
    }
    if (raw && typeof raw === "object") {
      if (raw.Connected) {
        return {
          key: "connected",
          short: "Connected",
          label: "Connected (" + raw.Connected.endpoint + ")",
        };
      }
      if (raw.ConnectedExternal) {
        return {
          key: "connected",
          short: "Connected",
          label: "Connected (" + raw.ConnectedExternal.label + ")",
        };
      }
      if (raw.Failed) {
        return { key: "failed", short: "Failed", label: "Failed: " + raw.Failed };
      }
    }
    return { key: "disconnected", short: "Offline", label: "Disconnected" };
  }

  function updateStatusPills(rawState) {
    const info = formatTunnelState(rawState);
    document.querySelectorAll("[data-tunnel-status]").forEach((el) => {
      el.setAttribute("data-state", info.key);
      el.title = info.label;
      const labelEl = el.querySelector(".status-label");
      if (labelEl) {
        labelEl.textContent = info.short;
      } else {
        el.textContent = info.label;
      }
    });
    document.dispatchEvent(new CustomEvent("mewser:state", { detail: { raw: rawState, info } }));
  }

  function initTunnelToggles() {
    document.querySelectorAll("[data-tunnel-toggle]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        const state = btn.getAttribute("data-state") || "disconnected";
        if (state === "starting" || state === "stopping") return;
        const endpoint = state === "connected" ? "/api/tunnel/disconnect" : "/api/tunnel/connect";
        btn.disabled = true;
        try {
          const res = await fetch(endpoint, { method: "POST", credentials: "same-origin" });
          if (!res.ok) {
            let errMsg = "HTTP " + res.status;
            try {
              const text = await res.text();
              if (text) {
                const parsed = JSON.parse(text);
                errMsg = parsed.message || text;
              }
            } catch (_) {}
            updateStatusPills({ Failed: errMsg });
          }
        } catch (err) {
          updateStatusPills({ Failed: String(err && err.message ? err.message : "request failed") });
        } finally {
          btn.disabled = false;
        }
      });
    });
  }

  function appendLogLine(line) {
    const box = document.getElementById("log-output");
    if (!box) return;
    const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 24;
    box.textContent += (box.textContent ? "\n" : "") + line;
    if (atBottom) box.scrollTop = box.scrollHeight;
  }

  function startEventStream() {
    if (!window.EventSource) return;
    if (
      !document.querySelector("[data-tunnel-status]") &&
      !document.querySelector("[data-stats-bar]") &&
      !document.getElementById("log-output")
    ) {
      return;
    }
    const source = new EventSource("/api/events");
    source.addEventListener("state", (ev) => {
      try {
        updateStatusPills(JSON.parse(ev.data));
      } catch (_) {}
    });
    source.addEventListener("log", (ev) => {
      appendLogLine(ev.data);
    });
    source.addEventListener("stats", (ev) => {
      try {
        document.dispatchEvent(new CustomEvent("mewser:stats", { detail: JSON.parse(ev.data) }));
      } catch (_) {}
    });
    source.addEventListener("scan_progress", (ev) => {
      try {
        document.dispatchEvent(new CustomEvent("mewser:scan-progress", { detail: JSON.parse(ev.data) }));
      } catch (_) {}
    });
    source.addEventListener("scan_done", (ev) => {
      try {
        document.dispatchEvent(new CustomEvent("mewser:scan-done", { detail: JSON.parse(ev.data) }));
      } catch (_) {}
    });
  }

  function populateSwitchers(profiles, activeId) {
    document.querySelectorAll("[data-profile-switcher]").forEach((sel) => {
      sel.innerHTML = "";
      if (!profiles || profiles.length === 0) {
        sel.hidden = true;
        return;
      }
      profiles.forEach((p) => {
        const opt = document.createElement("option");
        opt.value = p.id;
        opt.textContent = p.name || p.id;
        sel.appendChild(opt);
      });
      if (activeId) sel.value = activeId;
      sel.hidden = false;
    });
  }

  function initProfileSwitchers() {
    const switchers = document.querySelectorAll("[data-profile-switcher]");
    if (!switchers.length) return;
    switchers.forEach((sel) => {
      sel.addEventListener("change", async () => {
        const id = sel.value;
        if (!id) return;
        const res = await fetch("/api/profiles/select", {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ id }),
        });
        if (res.ok) {
          await fetch("/api/tunnel/connect", {
            method: "POST",
            credentials: "same-origin",
          });
          document.dispatchEvent(new CustomEvent("mewser:profiles-updated"));
        }
      });
    });

    fetch("/api/profiles", { credentials: "same-origin" })
      .then((r) => (r.ok ? r.json() : null))
      .then((data) => {
        if (data) populateSwitchers(data.profiles, data.active_profile_id);
      })
      .catch(() => {});
  }

  function initControls() {
    document.querySelectorAll("[data-theme-toggle]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const next = currentTheme() === "dark" ? "light" : "dark";
        applyTheme(next);
        try {
          localStorage.setItem(THEME_KEY, next);
        } catch (_) {}
      });
    });

    document.querySelectorAll("[data-font-delta]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const delta = parseFloat(btn.getAttribute("data-font-delta") || "0");
        applyReaderSize(readReaderSize() + delta * STEP_SIZE);
      });
    });
  }

  function selectedBackend() {
    const checked = document.querySelector('input[name="backend-type"]:checked');
    return checked ? checked.value : "master_dns";
  }

  function setSelectedBackend(type) {
    const canonical = type === "masterdns" ? "master_dns" : (type || "master_dns");
    const radio = document.querySelector('input[name="backend-type"][value="' + canonical + '"]');
    if (radio) radio.checked = true;
    document.getElementById("backend-masterdns").hidden = canonical !== "master_dns";
    document.getElementById("backend-custom-proxy").hidden = canonical !== "custom_proxy";
    document.getElementById("backend-direct").hidden = canonical !== "direct";
  }

  function initSettings() {
    const form = document.getElementById("settings-form");
    if (!form) return;

    const notice = document.getElementById("settings-notice");
    const shareNotice = document.getElementById("share-notice");
    const profileSelect = document.getElementById("profile-select");
    const transportSel = document.getElementById("transport-type");
    const socksFields = document.getElementById("socks-fields");
    const fixedFields = document.getElementById("fixed-fields");
    const failoverBox = document.getElementById("auto-failover");
    let currentCfg = { profiles: [], active_profile_id: null, auto_failover: false, timeout_secs: 30 };

    const setNotice = (msg) => { if (notice) notice.textContent = msg; };
    const setShareNotice = (msg) => { if (shareNotice) shareNotice.textContent = msg; };

    function toggleTransportFields() {
      const isSocks = transportSel.value === "socks5";
      socksFields.hidden = !isSocks;
      fixedFields.hidden = isSocks;
      if (isSocks) {
        const proxyAddr = document.getElementById("socks-proxy-addr");
        const gwEndpoint = document.getElementById("socks-gateway-endpoint");
        if (!proxyAddr.value.trim()) proxyAddr.value = "127.0.0.1:1080";
        if (!gwEndpoint.value.trim()) gwEndpoint.value = "127.0.0.1:4040";
      } else {
        const fixedEndpoint = document.getElementById("fixed-endpoint");
        if (!fixedEndpoint.value.trim()) fixedEndpoint.value = "127.0.0.1:4040";
      }
    }

    function fillForm(profile) {
      document.getElementById("timeout-secs").value = currentCfg.timeout_secs || 30;
      if (!profile) {
        document.getElementById("profile-id").value = "";
        document.getElementById("profile-name").value = "";
        document.getElementById("gateway-token").value = "";
        setSelectedBackend("master_dns");
        toggleTransportFields();
        return;
      }
      document.getElementById("profile-id").value = profile.id || "";
      document.getElementById("profile-name").value = profile.name || "";
      document.getElementById("gateway-token").value =
        profile.gateway_auth_token || currentCfg.gateway_auth_token || "";

      const b = profile.backend || { type: "direct", gateway_endpoint: "" };
      const bType = b.type === "masterdns" ? "master_dns" : (b.type || "master_dns");
      setSelectedBackend(bType);
      if (bType === "master_dns") {
        document.getElementById("profile-domain").value = b.domain || "";
        document.getElementById("profile-resolvers").value = (b.resolvers || []).join("\n");
        document.getElementById("profile-enc-method").value = String(
          b.encryption_method !== undefined ? b.encryption_method : 1
        );
        document.getElementById("profile-key").value = b.encryption_key || "";
        document.getElementById("profile-args").value = (b.extra_args || []).join(" ");
        const tr = b.transport || { type: "fixed_tcp", endpoint: "127.0.0.1:4040" };
        transportSel.value = tr.type;
        if (tr.type === "socks5") {
          document.getElementById("socks-proxy-addr").value = tr.proxy_addr || "127.0.0.1:1080";
          document.getElementById("socks-gateway-endpoint").value = tr.gateway_endpoint || "127.0.0.1:4040";
          document.getElementById("socks-user").value = (tr.auth && tr.auth.username) || "";
          document.getElementById("socks-pass").value = (tr.auth && tr.auth.password) || "";
        } else {
          document.getElementById("fixed-endpoint").value = tr.endpoint || "127.0.0.1:4040";
        }
        toggleTransportFields();
      } else if (b.type === "custom_proxy") {
        document.getElementById("custom-proxy-url").value = b.proxy_url || "";
        document.getElementById("custom-gateway-endpoint").value = b.gateway_endpoint || "";
      } else {
        document.getElementById("direct-gateway-endpoint").value = b.gateway_endpoint || "";
      }
    }

    function refreshProfileSelect() {
      profileSelect.innerHTML = "";
      (currentCfg.profiles || []).forEach((p) => {
        const opt = document.createElement("option");
        opt.value = p.id;
        opt.textContent = (p.name || p.id) + " (" + (p.backend ? p.backend.type : "master_dns") + ")";
        profileSelect.appendChild(opt);
      });
      if (currentCfg.active_profile_id) profileSelect.value = currentCfg.active_profile_id;
      populateSwitchers(currentCfg.profiles, currentCfg.active_profile_id);
    }

    async function loadConfig(preferredId) {
      const res = await fetch("/api/config", { credentials: "same-origin" });
      if (!res.ok) {
        setNotice("Failed to load config (HTTP " + res.status + ")");
        return;
      }
      currentCfg = await res.json();
      if (failoverBox) failoverBox.checked = Boolean(currentCfg.auto_failover);
      refreshProfileSelect();
      const targetId = preferredId || currentCfg.active_profile_id;
      const profile =
        (currentCfg.profiles || []).find((p) => p.id === targetId) ||
        (currentCfg.profiles || [])[0] ||
        null;
      if (profile) profileSelect.value = profile.id;
      fillForm(profile);
    }

    function buildProfileFromForm() {
      const kind = selectedBackend();
      let backend;
      if (kind === "master_dns") {
        let transport;
        if (transportSel.value === "socks5") {
          const user = document.getElementById("socks-user").value.trim();
          const pass = document.getElementById("socks-pass").value;
          transport = {
            type: "socks5",
            proxy_addr: document.getElementById("socks-proxy-addr").value.trim(),
            auth: user ? { username: user, password: pass } : null,
            gateway_endpoint: document.getElementById("socks-gateway-endpoint").value.trim(),
          };
        } else {
          transport = {
            type: "fixed_tcp",
            endpoint: document.getElementById("fixed-endpoint").value.trim(),
          };
        }
        backend = {
          type: "master_dns",
          domain: document.getElementById("profile-domain").value.trim(),
          resolvers: document.getElementById("profile-resolvers").value
            .split(/\r?\n/)
            .map((line) => line.split("#")[0])
            .join(",")
            .split(/[,\s]+/)
            .map((s) => s.trim())
            .filter(Boolean),
          encryption_method: parseInt(document.getElementById("profile-enc-method").value, 10) || 0,
          encryption_key: document.getElementById("profile-key").value,
          transport,
          extra_args: document.getElementById("profile-args").value.split(/\s+/).filter(Boolean),
        };
      } else if (kind === "custom_proxy") {
        backend = {
          type: "custom_proxy",
          proxy_url: document.getElementById("custom-proxy-url").value.trim(),
          gateway_endpoint: document.getElementById("custom-gateway-endpoint").value.trim(),
        };
      } else {
        backend = {
          type: "direct",
          gateway_endpoint: document.getElementById("direct-gateway-endpoint").value.trim(),
        };
      }

      return {
        id: document.getElementById("profile-id").value.trim(),
        name: document.getElementById("profile-name").value.trim() || "Default",
        backend,
        gateway_auth_token: document.getElementById("gateway-token").value.trim() || null,
      };
    }

    document.querySelectorAll('input[name="backend-type"]').forEach((r) => {
      r.addEventListener("change", () => setSelectedBackend(selectedBackend()));
    });
    transportSel.addEventListener("change", toggleTransportFields);
    profileSelect.addEventListener("change", () => {
      const p = (currentCfg.profiles || []).find((item) => item.id === profileSelect.value);
      fillForm(p || null);
    });
    document.addEventListener("mewser:profiles-updated", () => loadConfig());

    document.getElementById("btn-new-profile").addEventListener("click", () => {
      fillForm(null);
      document.getElementById("profile-name").focus();
      setNotice("Fill in the new profile fields and click Save Profile.");
    });

    document.getElementById("btn-delete-profile").addEventListener("click", async () => {
      const id = profileSelect.value || document.getElementById("profile-id").value.trim();
      if (!id) return;
      const res = await fetch("/api/profiles/" + encodeURIComponent(id), {
        method: "DELETE",
        credentials: "same-origin",
      });
      if (!res.ok) {
        setNotice("Delete failed: " + (await res.text()));
        return;
      }
      setNotice("Profile deleted.");
      await loadConfig();
    });

    if (failoverBox) {
      failoverBox.addEventListener("change", async () => {
        const payload = { ...currentCfg, auto_failover: failoverBox.checked };
        const res = await fetch("/api/config", {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(payload),
        });
        setNotice(res.ok ? "Auto-failover updated." : "Update failed: " + (await res.text()));
        if (res.ok) currentCfg.auto_failover = failoverBox.checked;
      });
    }

    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const profile = buildProfileFromForm();
      const res = await fetch("/api/profiles", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(profile),
      });
      if (!res.ok) {
        setNotice("Save failed: " + (await res.text()));
        return;
      }
      const saved = await res.json();
      const savedProfile = saved.profiles[saved.profiles.length - 1];
      const targetId = profile.id || (savedProfile && savedProfile.id);
      if (targetId) {
        await fetch("/api/profiles/select", {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ id: targetId }),
        });
      }
      const timeoutSecs = parseInt(document.getElementById("timeout-secs").value, 10) || 30;
      if (timeoutSecs !== currentCfg.timeout_secs) {
        await fetch("/api/config", {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ ...saved, active_profile_id: targetId, timeout_secs: timeoutSecs }),
        });
      }
      setNotice("Profile saved.");
      await loadConfig(targetId);
    });

    document.getElementById("btn-import-uri").addEventListener("click", async () => {
      const uri = document.getElementById("import-uri-input").value.trim();
      if (!uri) {
        setShareNotice("Paste a mewser://v1/... link first.");
        return;
      }
      const res = await fetch("/api/profile/import-uri", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ uri }),
      });
      if (!res.ok) {
        setShareNotice("Import failed: " + (await res.text()));
        return;
      }
      const data = await res.json();
      document.getElementById("import-uri-input").value = "";
      setShareNotice("Imported profile: " + data.profile.name);
      await loadConfig(data.profile.id);
    });

    document.getElementById("btn-export-uri").addEventListener("click", async () => {
      const res = await fetch("/api/profile/export-uri", { credentials: "same-origin" });
      if (!res.ok) {
        setShareNotice("Export failed: " + (await res.text()));
        return;
      }
      const data = await res.json();
      try {
        await navigator.clipboard.writeText(data.uri);
        setShareNotice("Share link copied for '" + data.profile_name + "'.");
      } catch (_) {
        document.getElementById("import-uri-input").value = data.uri;
        setShareNotice("Generated share link (copy from box above).");
      }
    });

    document.getElementById("btn-connect").addEventListener("click", async () => {
      const res = await fetch("/api/tunnel/connect", { method: "POST", credentials: "same-origin" });
      setNotice(res.ok ? "Connected." : "Connect failed: " + (await res.text()));
    });
    document.getElementById("btn-disconnect").addEventListener("click", async () => {
      const res = await fetch("/api/tunnel/disconnect", { method: "POST", credentials: "same-origin" });
      setNotice(res.ok ? "Disconnected." : "Disconnect failed: " + (await res.text()));
    });

    loadConfig().catch((err) => setNotice("Load error: " + err));
  }

  document.addEventListener("DOMContentLoaded", () => {
    initControls();
    initTunnelToggles();
    initProfileSwitchers();
    initSettings();
    startEventStream();
  });
})();
