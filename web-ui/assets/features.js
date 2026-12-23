(() => {
  const WIDTH_KEY = "mewser.readerWidth";
  const RECENT_KEY = "mewser.recentSearches";
  const MAX_RECENT = 8;

  const FILTER_SCOPES = [
    { label: "All", site: "" },
    { label: "Wikipedia", site: "site:wikipedia.org" },
    { label: "GitHub", site: "site:github.com" },
    { label: "MDN / Docs", site: "site:developer.mozilla.org" },
    { label: "StackOverflow", site: "site:stackoverflow.com" },
  ];

  function formatBytes(n) {
    if (!n || n < 0) return "0 B";
    if (n < 1024) return n + " B";
    if (n < 1048576) return (n / 1024).toFixed(1) + " KB";
    return (n / 1048576).toFixed(2) + " MB";
  }

  function savingsText(wire, raw) {
    if (!raw) return "0%";
    const pct = Math.max(0, Math.round(((raw - wire) / raw) * 100));
    return pct + "% (" + formatBytes(wire) + " / " + formatBytes(raw) + ")";
  }

  function updateStatsBar(snap) {
    const bar = document.querySelector("[data-stats-bar]");
    if (!bar || !snap) return;
    const latEl = bar.querySelector("[data-stat-latency]");
    const lastEl = bar.querySelector("[data-stat-last]");
    const totalEl = bar.querySelector("[data-stat-total]");
    if (latEl) {
      latEl.textContent = snap.requests_count > 0 ? snap.last_latency_ms + " ms" : "\u2014";
    }
    if (lastEl) {
      lastEl.textContent =
        snap.requests_count > 0
          ? "Page zstd: " + savingsText(snap.last_wire_bytes, snap.last_raw_bytes)
          : "Page zstd: \u2014";
    }
    if (totalEl) {
      totalEl.textContent =
        snap.requests_count > 0
          ? "Session: " + savingsText(snap.total_wire_bytes, snap.total_raw_bytes)
          : "Session: 0 B";
    }
  }

  function initStatsBar() {
    if (!document.querySelector("[data-stats-bar]")) return;
    document.addEventListener("mewser:stats", (ev) => updateStatsBar(ev.detail));
    fetch("/api/stats", { credentials: "same-origin" })
      .then((r) => (r.ok ? r.json() : null))
      .then((snap) => updateStatsBar(snap))
      .catch(() => {});
  }

  function stripSitePrefix(q) {
    return q.replace(/(^|\s)site:\S+/gi, " ").replace(/\s+/g, " ").trim();
  }

  function currentSitePrefix(q) {
    const m = q.match(/(^|\s)(site:\S+)/i);
    return m ? m[2].toLowerCase() : "";
  }

  function initFilterChips() {
    const bars = document.querySelectorAll("[data-filter-chips]");
    if (!bars.length) return;
    const form = document.querySelector('form[action="/go"]');
    const input = form ? form.querySelector('input[name="q"]') : null;
    if (!input) return;

    bars.forEach((bar) => {
      bar.innerHTML = "";
      const activeSite = currentSitePrefix(input.value);
      FILTER_SCOPES.forEach((scope) => {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "filter-chip";
        btn.textContent = scope.label;
        const isActive = scope.site ? activeSite === scope.site : !activeSite;
        btn.setAttribute("aria-pressed", isActive ? "true" : "false");
        btn.addEventListener("click", () => {
          const base = stripSitePrefix(input.value);
          input.value = scope.site ? (base ? scope.site + " " + base : scope.site + " ") : base;
          bar.querySelectorAll(".filter-chip").forEach((c) => c.setAttribute("aria-pressed", "false"));
          btn.setAttribute("aria-pressed", "true");
          if (base && document.body.dataset.page === "search") {
            form.submit();
          } else {
            input.focus();
          }
        });
        bar.appendChild(btn);
      });
    });
  }

  function loadRecentSearches() {
    try {
      const parsed = JSON.parse(localStorage.getItem(RECENT_KEY) || "[]");
      return Array.isArray(parsed) ? parsed.filter((x) => typeof x === "string") : [];
    } catch (_) {
      return [];
    }
  }

  function saveRecentSearch(q) {
    const clean = q.trim();
    if (!clean || /^https?:\/\//i.test(clean)) return;
    const items = [clean, ...loadRecentSearches().filter((x) => x !== clean)].slice(0, MAX_RECENT);
    try {
      localStorage.setItem(RECENT_KEY, JSON.stringify(items));
    } catch (_) {}
  }

  function initRecentSearches() {
    const form = document.querySelector('form[action="/go"]');
    if (form) {
      form.addEventListener("submit", () => {
        const inp = form.querySelector('input[name="q"]');
        if (inp) saveRecentSearch(inp.value);
      });
      if (document.body.dataset.page === "search") {
        const inp = form.querySelector('input[name="q"]');
        if (inp && inp.value.trim()) saveRecentSearch(inp.value);
      }
    }

    const wrap = document.querySelector("[data-recent-searches]");
    if (!wrap) return;
    const list = wrap.querySelector("[data-recent-list]");
    const clearBtn = wrap.querySelector("[data-recent-clear]");

    function render() {
      const items = loadRecentSearches();
      list.innerHTML = "";
      if (!items.length) {
        wrap.hidden = true;
        return;
      }
      wrap.hidden = false;
      items.forEach((q) => {
        const a = document.createElement("a");
        a.className = "recent-pill";
        a.href = "/search?q=" + encodeURIComponent(q);
        a.setAttribute("dir", "auto");
        a.textContent = q;
        list.appendChild(a);
      });
    }

    if (clearBtn) {
      clearBtn.addEventListener("click", () => {
        try {
          localStorage.removeItem(RECENT_KEY);
        } catch (_) {}
        render();
      });
    }
    render();
  }

  function initSavedLibrary() {
    const section = document.querySelector("[data-saved-library]");
    if (!section) return;
    const list = section.querySelector("[data-saved-list]");

    function render(items) {
      list.innerHTML = "";
      if (!items || !items.length) {
        section.hidden = true;
        return;
      }
      section.hidden = false;
      items.forEach((item) => {
        const row = document.createElement("div");
        row.className = "saved-item";

        const info = document.createElement("div");
        info.className = "saved-info";
        const link = document.createElement("a");
        link.href = "/bookmarks/" + encodeURIComponent(item.id);
        link.className = "saved-title";
        link.setAttribute("dir", "auto");
        link.textContent = item.title || item.url;
        const meta = document.createElement("div");
        meta.className = "saved-meta";
        const mins = Math.max(1, Math.ceil((item.word_count || 1) / 200));
        meta.textContent = (item.host || "") + " \u00b7 " + mins + " min read";
        info.appendChild(link);
        info.appendChild(meta);

        const del = document.createElement("button");
        del.type = "button";
        del.className = "icon-btn saved-del";
        del.textContent = "Delete";
        del.addEventListener("click", async () => {
          const res = await fetch("/api/bookmarks/" + encodeURIComponent(item.id), {
            method: "DELETE",
            credentials: "same-origin",
          });
          if (res.ok) refresh();
        });

        row.appendChild(info);
        row.appendChild(del);
        list.appendChild(row);
      });
    }

    function refresh() {
      fetch("/api/bookmarks", { credentials: "same-origin" })
        .then((r) => (r.ok ? r.json() : []))
        .then(render)
        .catch(() => {});
    }

    refresh();
  }

  function applyReaderWidth(width) {
    const allowed = ["compact", "normal", "wide"];
    const next = allowed.includes(width) ? width : "normal";
    document.documentElement.setAttribute("data-reader-width", next);
    document.querySelectorAll("[data-width-opt]").forEach((btn) => {
      btn.setAttribute("aria-pressed", btn.getAttribute("data-width-opt") === next ? "true" : "false");
    });
    try {
      localStorage.setItem(WIDTH_KEY, next);
    } catch (_) {}
  }

  function initReaderExtras() {
    const article = document.querySelector(".reader-article");
    if (!article) return;

    try {
      applyReaderWidth(localStorage.getItem(WIDTH_KEY) || "normal");
    } catch (_) {
      applyReaderWidth("normal");
    }

    document.querySelectorAll("[data-width-opt]").forEach((btn) => {
      btn.addEventListener("click", () => applyReaderWidth(btn.getAttribute("data-width-opt")));
    });

    const saveBtn = document.getElementById("btn-save-offline");
    if (!saveBtn) return;

    async function toggleSave() {
      const savedId = saveBtn.getAttribute("data-saved-id") || "";
      const url = saveBtn.getAttribute("data-url") || "";
      saveBtn.disabled = true;
      try {
        if (savedId) {
          const res = await fetch("/api/bookmarks/" + encodeURIComponent(savedId), {
            method: "DELETE",
            credentials: "same-origin",
          });
          if (res.ok) {
            saveBtn.setAttribute("data-saved-id", "");
            saveBtn.setAttribute("aria-pressed", "false");
            saveBtn.textContent = "Save Offline";
          }
        } else if (url) {
          const res = await fetch("/api/bookmarks", {
            method: "POST",
            credentials: "same-origin",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ url }),
          });
          if (res.ok) {
            const meta = await res.json();
            saveBtn.setAttribute("data-saved-id", meta.id);
            saveBtn.setAttribute("aria-pressed", "true");
            saveBtn.textContent = "Saved Offline";
          }
        }
      } finally {
        saveBtn.disabled = false;
      }
    }

    saveBtn.addEventListener("click", toggleSave);
    document.addEventListener("mewser:toggle-save", toggleSave);
  }

  function initClickToLoadImages() {
    const cards = Array.from(document.querySelectorAll(".img-card"));
    if (!cards.length) return;

    async function loadCard(card) {
      if (card.dataset.loaded === "1" || card.dataset.loading === "1") return;
      const url = card.getAttribute("data-img-url");
      const loadBtn = card.querySelector("[data-img-load]");
      const toggleBtn = card.querySelector("[data-img-toggle]");
      const sizeEl = card.querySelector("[data-img-size]");
      const slot = card.querySelector("[data-img-slot]");
      if (!url || !loadBtn || !slot) return;

      card.dataset.loading = "1";
      loadBtn.disabled = true;
      loadBtn.textContent = "Loading...";
      if (sizeEl) sizeEl.textContent = "";

      try {
        const res = await fetch("/api/image?url=" + encodeURIComponent(url), {
          credentials: "same-origin",
        });
        if (!res.ok) throw new Error("HTTP " + res.status);
        const wireHdr = parseInt(res.headers.get("x-mewser-wire-bytes") || "", 10);
        const blob = await res.blob();
        const objUrl = URL.createObjectURL(blob);
        const img = document.createElement("img");
        img.src = objUrl;
        img.alt = (card.querySelector(".img-card-label") || {}).textContent || "";
        slot.innerHTML = "";
        slot.appendChild(img);
        slot.hidden = false;
        card.dataset.loaded = "1";
        loadBtn.hidden = true;
        if (toggleBtn) {
          toggleBtn.hidden = false;
          toggleBtn.textContent = "Hide";
        }
        if (sizeEl) {
          const bytes = Number.isFinite(wireHdr) && wireHdr > 0 ? wireHdr : blob.size;
          sizeEl.textContent = formatBytes(bytes);
        }
      } catch (err) {
        loadBtn.disabled = false;
        loadBtn.textContent = "Retry Image";
        if (sizeEl) sizeEl.textContent = String(err.message || "failed");
      } finally {
        card.dataset.loading = "0";
      }
    }

    cards.forEach((card) => {
      const loadBtn = card.querySelector("[data-img-load]");
      const toggleBtn = card.querySelector("[data-img-toggle]");
      const slot = card.querySelector("[data-img-slot]");
      if (loadBtn) loadBtn.addEventListener("click", () => loadCard(card));
      if (toggleBtn && slot) {
        toggleBtn.addEventListener("click", () => {
          slot.hidden = !slot.hidden;
          toggleBtn.textContent = slot.hidden ? "Show" : "Hide";
        });
      }
    });

    const loadAllBtn = document.getElementById("btn-load-all-images");
    if (loadAllBtn) {
      loadAllBtn.addEventListener("click", async () => {
        const pending = cards.filter((c) => c.dataset.loaded !== "1");
        if (!pending.length) return;
        loadAllBtn.disabled = true;
        loadAllBtn.textContent = "Loading...";
        let idx = 0;
        async function worker() {
          while (idx < pending.length) {
            const card = pending[idx++];
            await loadCard(card);
          }
        }
        await Promise.all([worker(), worker()]);
        loadAllBtn.textContent = "Images Loaded";
      });
    }
  }

  function initShortcuts() {
    document.addEventListener("keydown", (ev) => {
      if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
      const target = ev.target;
      const inField =
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable);

      if (ev.key === "Escape") {
        if (inField && target.blur) {
          target.blur();
          return;
        }
        document.querySelectorAll("details[open]").forEach((d) => {
          d.open = false;
        });
        return;
      }

      if (inField) return;

      if (ev.key === "/") {
        const search = document.querySelector('input[type="search"], input[name="q"]');
        if (search) {
          ev.preventDefault();
          search.focus();
          search.select();
        }
      } else if (ev.key === "b" || ev.key === "B") {
        if (document.getElementById("btn-save-offline")) {
          ev.preventDefault();
          document.dispatchEvent(new CustomEvent("mewser:toggle-save"));
        }
      } else if (ev.key === "-") {
        const dec = document.querySelector('[data-font-delta="-1"]');
        if (dec) {
          ev.preventDefault();
          dec.click();
        }
      } else if (ev.key === "=" || ev.key === "+") {
        const inc = document.querySelector('[data-font-delta="1"]');
        if (inc) {
          ev.preventDefault();
          inc.click();
        }
      }
    });
  }

  document.addEventListener("DOMContentLoaded", () => {
    initStatsBar();
    initFilterChips();
    initRecentSearches();
    initSavedLibrary();
    initReaderExtras();
    initClickToLoadImages();
    initShortcuts();
  });
})();
