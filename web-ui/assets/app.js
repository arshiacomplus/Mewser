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
      return { key: raw.toLowerCase(), label: raw };
    }
    if (raw && typeof raw === "object") {
      if (raw.Connected) {
        return { key: "connected", label: "Connected (" + raw.Connected.endpoint + ")" };
      }
      if (raw.Failed) {
        return { key: "failed", label: "Failed: " + raw.Failed };
      }
    }
    return { key: "disconnected", label: "Disconnected" };
  }

  function updateStatusPills(rawState) {
    const info = formatTunnelState(rawState);
    document.querySelectorAll("[data-tunnel-status]").forEach((el) => {
      el.setAttribute("data-state", info.key);
      el.textContent = info.label;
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
    if (!document.querySelector("[data-tunnel-status]") && !document.getElementById("log-output")) {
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

  function initSettings() {
    const form = document.getElementById("settings-form");
    if (!form) return;

    const notice = document.getElementById("settings-notice");
    const transportSel = document.getElementById("transport-type");
    const socksFields = document.getElementById("socks-fields");
    const fixedFields = document.getElementById("fixed-fields");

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

    function setNotice(msg) {
      if (notice) notice.textContent = msg;
    }

    transportSel.addEventListener("change", toggleTransportFields);
    toggleTransportFields();

    async function loadConfig() {
      const res = await fetch("/api/config", { credentials: "same-origin" });
      if (!res.ok) {
        setNotice("Failed to load config (HTTP " + res.status + ")");
        return;
      }
      const cfg = await res.json();
      const profile =
        (cfg.profiles || []).find((p) => p.id === cfg.selected_profile_id) ||
        (cfg.profiles || [])[0] ||
        null;

      document.getElementById("gateway-token").value = cfg.gateway_auth_token || "";
      document.getElementById("timeout-secs").value = cfg.timeout_secs || 30;
      if (!profile) return;

      document.getElementById("profile-id").value = profile.id || "default";
      document.getElementById("profile-name").value = profile.name || "Default";
      document.getElementById("profile-domain").value = profile.domain || "";
      document.getElementById("profile-resolvers").value = (profile.resolvers || []).join(", ");
      document.getElementById("profile-enc-method").value = String(
        profile.encryption_method !== undefined ? profile.encryption_method : 1
      );
      document.getElementById("profile-key").value = profile.encryption_key || "";
      document.getElementById("profile-args").value = (profile.extra_args || []).join(" ");

      const tr = profile.transport || { type: "fixed_tcp", endpoint: "127.0.0.1:4040" };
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
    }

    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const id = document.getElementById("profile-id").value.trim() || "default";
      const resolvers = document
        .getElementById("profile-resolvers")
        .value.split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const extraArgs = document
        .getElementById("profile-args")
        .value.split(/\s+/)
        .filter(Boolean);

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

      const payload = {
        selected_profile_id: id,
        profiles: [
          {
            id,
            name: document.getElementById("profile-name").value.trim() || "Default",
            domain: document.getElementById("profile-domain").value.trim(),
            resolvers,
            encryption_method: parseInt(document.getElementById("profile-enc-method").value, 10) || 0,
            encryption_key: document.getElementById("profile-key").value,
            transport,
            extra_args: extraArgs,
          },
        ],
        gateway_auth_token: document.getElementById("gateway-token").value || null,
        timeout_secs: parseInt(document.getElementById("timeout-secs").value, 10) || 30,
      };

      const res = await fetch("/api/config", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      if (!res.ok) {
        const text = await res.text();
        setNotice("Save failed: " + text);
        return;
      }
      setNotice("Settings saved.");
      await loadConfig();
    });

    const connectBtn = document.getElementById("btn-connect");
    const disconnectBtn = document.getElementById("btn-disconnect");
    if (connectBtn) {
      connectBtn.addEventListener("click", async () => {
        const res = await fetch("/api/tunnel/connect", {
          method: "POST",
          credentials: "same-origin",
        });
        setNotice(res.ok ? "Tunnel connect requested." : "Connect failed: " + (await res.text()));
      });
    }
    if (disconnectBtn) {
      disconnectBtn.addEventListener("click", async () => {
        const res = await fetch("/api/tunnel/disconnect", {
          method: "POST",
          credentials: "same-origin",
        });
        setNotice(res.ok ? "Tunnel disconnected." : "Disconnect failed: " + (await res.text()));
      });
    }

    loadConfig().catch((err) => setNotice("Load error: " + err));
  }

  document.addEventListener("DOMContentLoaded", () => {
    initControls();
    initSettings();
    startEventStream();
  });
})();
