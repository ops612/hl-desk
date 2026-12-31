// Answers instead of Rust (test-ui only, never shipped). Notes and prompts live in window.__db;
// window.__calls lists what was asked; window.__emit(event, payload) plays Rust.
(function () {
  const now = Date.now();
  const db = (window.__db = {
    notes: [{ id: 1, body: "Shopping\nmilk", updatedAt: now - 60000 }, { id: 2, body: "Ideas", updatedAt: now - 120000 }],
    prompts: [{ id: 1, name: "Reply", body: "Write a kind reply", tags: ["email"], pinned: false, updatedAt: now - 60000 }],
    clip: [
      { id: 1, kind: "text", text: "Meeting moved to 3 pm on Friday", files: [], missing: 0, createdAt: now / 1000 - 60, pinned: false, from: "MacBook Air" },
      { id: 2, kind: "text", text: "A long text that goes over more than one line, to see where the name of the other computer ends up below it", files: [], missing: 0, createdAt: now / 1000 - 600, pinned: true, from: "Office PC with a very long computer name that does not fit" },
      { id: 3, kind: "files", text: "a.pdf", files: ["C:/a.pdf"], missing: 0, createdAt: now / 1000 - 700, pinned: false },
    ],
  });
  let next = 100, cb = 1;
  const handlers = {};
  window.__calls = [];
  window.__sync = null;
  window.__emit = (event, payload) => (handlers[event] || []).forEach((id) => window["_" + id]({ event, id: 0, payload }));
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  const save = (list, a, fields) => {
    const at = list.find((n) => n.id === a.id);
    const updatedAt = Date.now();
    if (at && at.updatedAt === a.base) { Object.assign(at, fields, { updatedAt }); return { id: at.id, updatedAt }; }
    list.push({ id: next, pinned: false, tags: [], name: "", ...fields, updatedAt });
    return { id: next++, updatedAt };
  };
  const cut = (n) => ({ id: n.id, title: n.body.split("\n")[0], preview: n.body.split("\n")[1] || "", updatedAt: n.updatedAt });
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    transformCallback(fn) { const id = cb++; window["_" + id] = fn; return id; },
    unregisterCallback() {}, convertFileSrc: (p) => p,
    async invoke(cmd, a) {
      window.__calls.push([cmd, a]);
      switch (cmd) {
        case "sync_status": return window.__sync;
        case "clipboard_list": return structuredClone(db.clip);
        case "clipboard_get_settings": return { keepHours: 24 };
        case "notes_list": return db.notes.filter((n) => n.body.includes(a.query)).map(cut);
        case "notes_get": return structuredClone(db.notes.find((n) => n.id === a.id) ?? null);
        case "notes_create": db.notes.push({ id: next, body: "", updatedAt: Date.now() }); return { ...db.notes.at(-1), id: next++ };
        case "notes_save": return save(db.notes, a, { body: a.body });
        case "notes_delete": case "prompts_delete": {
          const list = cmd === "notes_delete" ? "notes" : "prompts", had = db[list].length;
          db[list] = db[list].filter((n) => n.id !== a.id || n.updatedAt !== a.base);
          return db[list].length < had;
        }
        case "prompts_list": return structuredClone(db.prompts);
        case "prompts_save": return save(db.prompts, a, { name: a.name, body: a.body, tags: a.tags });
        case "screenshot_list": return [];
        case "notes_dictation_status": return { available: true, off: false };
        case "voice_status": return { enabled: false, installed: false, language: "auto" };
        case "settings_get": return { welcomeSeen: true, openAtLogin: true };
        case "shortcuts_get": return { open: "Ctrl+Shift+Space", capture: "Ctrl+Shift+Digit2", translate: "Ctrl+Shift+Digit1", speak: "Ctrl+Shift+KeyD" };
        case "plugin:app|version": return "0.1.23";
        case "plugin:event|listen": (handlers[a.event] ||= []).push(a.handler); return cb++;
        default: return null;
      }
    },
  };
})();
