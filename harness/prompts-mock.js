// Fake back end for the Prompts tab (harness only). ?seed=few|many|none
(function () {
  const seed = new URLSearchParams(location.search).get("seed") || "few";
  const now = Date.now();
  const P = (id, name, body, tags, pinned, ago) => ({ id, name, body, tags, pinned: !!pinned, updatedAt: now - ago * 60000 });
  let rows = seed === "none" ? [] : [
    P(1, "Reply to a customer", "Write a short, kind reply in English and Traditional Chinese to the message below. Keep it under 80 words.\n\n", ["email", "customer"], 1, 900),
    P(2, "Quotation from notes", "Turn my notes into a quotation table: item, quantity, unit price, total. Ask me for anything missing.", ["sales", "email"], 0, 30),
    P(3, "", "把以下內容翻譯成繁體中文（香港用語）\n保留所有英文名稱和數字。", ["translate"], 0, 60),
    P(4, "Poster idea", "Give me 5 poster ideas for an event. For each: headline, picture, colours.", ["design"], 1, 2000),
    P(5, "Meeting summary", "Summarise this meeting in 5 bullets. Then list who does what, and by when.", ["meeting"], 0, 90),
  ];
  if (seed === "many") for (let i = 6; i < 60; i++) rows.push(P(i, `Prompt number ${i} with quite a long name that does not fit on one line`, "Text ".repeat(300), [`tag ${i % 23}`, i % 2 ? "a very long tag name of 30 let" : "video"], 0, 100 + i));
  let next = 100, cb = 1; const handlers = {};
  window.__calls = []; window.__copied = null; window.__fail = "";
  window.__rows = () => rows;
  window.__emit = (ev, payload) => (handlers[ev] || []).forEach((id) => window["_" + id]({ event: ev, id: 0, payload }));
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    transformCallback(fn) { const id = cb++; window["_" + id] = fn; return id; },
    unregisterCallback() {}, convertFileSrc: (p) => p,
    async invoke(cmd, a) {
      window.__calls.push([cmd, a]);
      if (window.__fail && cmd === window.__fail) throw "disk is full";
      const at = rows.find((r) => r.id === a?.id);
      switch (cmd) {
        case "prompts_list": return structuredClone(rows);
        case "prompts_save": {
          if (a.id === null) { const r = P(next++, a.name, a.body, a.tags, 0, 0); r.updatedAt = Date.now(); rows.push(r); return r.id; }
          if (!at) throw "This prompt no longer exists.";
          Object.assign(at, { name: a.name, body: a.body, tags: a.tags, updatedAt: Date.now() }); return at.id;
        }
        case "prompts_pin": at.pinned = a.pinned; return null;
        case "prompts_delete": rows = rows.filter((r) => r.id !== a.id); return null;
        case "prompts_copy": if (!at.body.trim()) throw "This prompt has no text yet."; window.__copied = at.body; return null;
        case "plugin:window|hide": window.__hidden = (window.__hidden || 0) + 1; return null;
        case "plugin:app|version": return "0.1.22";
        case "settings_get": return { welcomeSeen: true, openAtLogin: true };
        case "clipboard_list": case "notes_list": case "screenshot_list": return [];
        case "shortcuts_get": return { open: "Ctrl+Shift+Space", capture: "Ctrl+Shift+Digit2", translate: "Ctrl+Shift+Digit1", speak: "Ctrl+Shift+KeyD" };
        case "clipboard_get_settings": return { keepHours: 24 };
        case "notes_dictation_status": return { available: true, off: false };
        case "voice_status": return { enabled: false, installed: false, language: "auto" };
        case "plugin:event|listen": (handlers[a.event] ||= []).push(a.handler); return cb++;
        default: return null;
      }
    },
  };
  localStorage.setItem("hl-desk.tab", new URLSearchParams(location.search).get("tab") || "prompts");
  if (!location.search.includes("pinned")) localStorage.removeItem("hl-desk.pinned");
})();
