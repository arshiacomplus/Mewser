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

  async function parseApiError(res) {
    let errMsg = "HTTP " + res.status;
    try {
      const text = await res.text();
      if (text) {
        const parsed = JSON.parse(text);
        errMsg = parsed.message || text;
      }
    } catch (_) {}
    return errMsg;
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
            updateStatusPills({ Failed: await parseApiError(res) });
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

  function initSettingsTabs() {
    const tabs = Array.from(document.querySelectorAll("[data-tab-target]"));
    if (!tabs.length) return;
    const panels = {
      connection: document.getElementById("panel-connection"),
      scanner: document.getElementById("panel-scanner"),
      logs: document.getElementById("panel-logs"),
    };

    function activate(name, updateHash) {
      const key = panels[name] ? name : "connection";
      tabs.forEach((tab) => {
        const active = tab.getAttribute("data-tab-target") === key;
        tab.setAttribute("aria-selected", active ? "true" : "false");
        tab.tabIndex = active ? 0 : -1;
      });
      Object.entries(panels).forEach(([k, panel]) => {
        if (panel) panel.hidden = k !== key;
      });
      if (updateHash && history.replaceState) {
        history.replaceState(null, "", "#" + key);
      }
      document.dispatchEvent(new CustomEvent("mewser:settings-tab", { detail: { tab: key } }));
    }

    tabs.forEach((tab, idx) => {
      tab.addEventListener("click", () => activate(tab.getAttribute("data-tab-target"), true));
      tab.addEventListener("keydown", (ev) => {
        if (ev.key === "ArrowRight" || ev.key === "ArrowLeft") {
          ev.preventDefault();
          const dir = ev.key === "ArrowRight" ? 1 : -1;
          const next = tabs[(idx + dir + tabs.length) % tabs.length];
          next.focus();
          activate(next.getAttribute("data-tab-target"), true);
        }
      });
    });

    document.querySelectorAll("[data-jump-tab]").forEach((btn) => {
      btn.addEventListener("click", () => activate(btn.getAttribute("data-jump-tab"), true));
    });

    const initial = (location.hash || "").replace(/^#/, "");
    activate(panels[initial] ? initial : "connection", false);
  }

  function initLogControls() {
    const box = document.getElementById("log-output");
    const copyBtn = document.getElementById("btn-copy-logs");
    const clearBtn = document.getElementById("btn-clear-logs");
    const note = document.getElementById("logs-notice");
    if (!box) return;
    const setNote = (msg, tone) => {
      if (!note) return;
      note.textContent = msg;
      if (tone) note.setAttribute("data-tone", tone);
      else note.removeAttribute("data-tone");
    };
    if (copyBtn) {
      copyBtn.addEventListener("click", async () => {
        const text = box.textContent || "";
        if (!text) {
          setNote("No logs to copy yet.", "");
          return;
        }
        try {
          await navigator.clipboard.writeText(text);
          setNote("Logs copied to clipboard.", "ok");
        } catch (_) {
          setNote("Clipboard unavailable; select and copy manually.", "err");
        }
      });
    }
    if (clearBtn) {
      clearBtn.addEventListener("click", () => {
        box.textContent = "";
        setNote("Logs cleared.", "");
      });
    }
  }

  function initSettings() {
    const form = document.getElementById("settings-form");
    if (!form) return;

    initSettingsTabs();
    initLogControls();

    const notice = document.getElementById("settings-notice");
    const shareNotice = document.getElementById("share-notice");
    const profileSelect = document.getElementById("profile-select");
    const transportSel = document.getElementById("transport-type");
    const socksFields = document.getElementById("socks-fields");
    const fixedFields = document.getElementById("fixed-fields");
    const failoverBox = document.getElementById("auto-failover");
    let currentCfg = { profiles: [], active_profile_id: null, auto_failover: false, timeout_secs: 30 };

    const setNotice = (msg, tone) => {
      if (!notice) return;
      notice.textContent = msg;
      if (tone) notice.setAttribute("data-tone", tone);
      else notice.removeAttribute("data-tone");
    };
    const setShareNotice = (msg, tone) => {
      if (!shareNotice) return;
      shareNotice.textContent = msg;
      if (tone) shareNotice.setAttribute("data-tone", tone);
      else shareNotice.removeAttribute("data-tone");
    };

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
        document.getElementById("profile-domain").value = "";
        document.getElementById("profile-resolvers").value = "";
        document.getElementById("profile-enc-method").value = "1";
        document.getElementById("profile-key").value = "";
        document.getElementById("profile-args").value = "";
        document.getElementById("socks-user").value = "";
        document.getElementById("socks-pass").value = "";
        document.getElementById("custom-proxy-url").value = "";
        document.getElementById("custom-gateway-endpoint").value = "";
        document.getElementById("direct-gateway-endpoint").value = "";
        setSelectedBackend("master_dns");
        toggleTransportFields();
        document.dispatchEvent(new CustomEvent("mewser:profile-loaded"));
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
      document.dispatchEvent(new CustomEvent("mewser:profile-loaded"));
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
        setNotice("Delete failed: " + (await parseApiError(res)), "err");
        return;
      }
      setNotice("Profile deleted.", "ok");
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
        if (res.ok) {
          currentCfg.auto_failover = failoverBox.checked;
          setNotice("Auto-failover updated.", "ok");
        } else {
          setNotice("Update failed: " + (await parseApiError(res)), "err");
        }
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
        setNotice("Save failed: " + (await parseApiError(res)), "err");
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
      setNotice("Profile saved.", "ok");
      await loadConfig(targetId);
    });

    document.getElementById("btn-import-uri").addEventListener("click", async () => {
      const uri = document.getElementById("import-uri-input").value.trim();
      if (!uri) {
        setShareNotice("Paste a mewser://v1/... link first.", "err");
        return;
      }
      const res = await fetch("/api/profile/import-uri", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ uri }),
      });
      if (!res.ok) {
        setShareNotice("Import failed: " + (await parseApiError(res)), "err");
        return;
      }
      const data = await res.json();
      document.getElementById("import-uri-input").value = "";
      setShareNotice("Imported profile: " + data.profile.name, "ok");
      await loadConfig(data.profile.id);
    });

    document.getElementById("btn-export-uri").addEventListener("click", async () => {
      const res = await fetch("/api/profile/export-uri", { credentials: "same-origin" });
      if (!res.ok) {
        setShareNotice("Export failed: " + (await parseApiError(res)), "err");
        return;
      }
      const data = await res.json();
      try {
        await navigator.clipboard.writeText(data.uri);
        setShareNotice("Share link copied for '" + data.profile_name + "'.", "ok");
      } catch (_) {
        const fold = document.querySelector(".import-fold");
        if (fold) fold.open = true;
        document.getElementById("import-uri-input").value = data.uri;
        setShareNotice("Generated share link (copy from box above).", "");
      }
    });

    document.getElementById("btn-connect").addEventListener("click", async () => {
      const res = await fetch("/api/tunnel/connect", { method: "POST", credentials: "same-origin" });
      if (res.ok) setNotice("Connected.", "ok");
      else setNotice("Connect failed: " + (await parseApiError(res)), "err");
    });
    document.getElementById("btn-disconnect").addEventListener("click", async () => {
      const res = await fetch("/api/tunnel/disconnect", { method: "POST", credentials: "same-origin" });
      if (res.ok) setNotice("Disconnected.", "");
      else setNotice("Disconnect failed: " + (await parseApiError(res)), "err");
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
