// Notes feature. Called once, the first time the Notes tab is shown.
// List view (search, +, rows) and editor view (plain textarea, autosave). No Save button.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { icon } from "../../icons";
import { barScales, clock, meterState, onLevel, type Meter } from "./voice-meter";
import "./voice-indicator.css";
import "./notes.css";
import { languageName } from "./languages";

interface NoteSummary {
  id: number;
  title: string;
  preview: string;
  updatedAt: number;
}

interface Note {
  id: number;
  title: string;
  body: string;
  updatedAt: number;
}

/** The note open in the editor. id is null until the first non-empty save creates it. */
interface Draft {
  id: number | null;
  body: string;
  dirty: boolean;
  /** The note's updatedAt as loaded or last saved: Rust sees by it that sync changed the note since. */
  base: number;
}

const AUTOSAVE_MS = 400;
const UNDO_MS = 5000;
const isMac = navigator.userAgent.includes("Mac");

const api = {
  list: (query: string) => invoke<NoteSummary[]>("notes_list", { query }),
  get: (id: number) => invoke<Note | null>("notes_get", { id }),
  create: () => invoke<Note>("notes_create"),
  save: (id: number, body: string, base: number) => invoke<{ id: number; updatedAt: number }>("notes_save", { id, body, base }),
  /** base: the updatedAt the person saw. False: changed on another computer since, so it stays. */
  remove: (id: number, base: number) => invoke<boolean>("notes_delete", { id, base }),
  dictationStatus: () => invoke<{ available: boolean; off: boolean }>("notes_dictation_status"),
  dictate: () => invoke<boolean>("notes_dictate"),
  dictationStop: (end: boolean) => invoke<void>("notes_dictation_stop", { end }),
  // Offline voice to text (Settings switch; Rust: voice.rs).
  voiceStatus: () => invoke<{ enabled: boolean; installed: boolean; language: string }>("voice_status"),
  voiceStop: () => invoke<string>("voice_stop"),
  voiceCancel: () => invoke<void>("voice_cancel"),
};

/** Same as the popover's blur guard in notes.rs: dictation may run this long after the click. */
const DICTATION_MS = 60_000;
/** No text this long after a start: dictation most likely did not start. */
const DICTATION_QUIET_MS = 10_000;
const DICTATION_TROUBLE = isMac
  ? "No dictation text yet. If it didn't start, check System Settings > Keyboard > Dictation."
  : "No dictation text yet. If it didn't start, check Settings > Privacy > Speech > Online speech recognition.";
/** Offline voice to text: recording stops by itself after this long (voice.rs stops at 120 s too). */
const OFFLINE_MAX_MS = 120_000;
const DICTATION_SETTINGS_URL = "x-apple.systempreferences:com.apple.Keyboard-Settings.extension";
/** Offline recording heard nothing for 3 s (voice-meter.ts); recording goes on. */
const NO_SOUND = "No sound. Check your mic.";
const NO_SOUND_TIP = isMac ? "System Settings > Sound > Input" : "Settings > System > Sound > Input";
/** The computer's own dictation is running: HL Desk can't tell whether it hears anything, so no
 *  "Listening" and no bars there, only that it is on. */
const OS_DICTATION_ON = isMac ? "Dictation is on (Esc to stop)" : "Windows voice typing is on (Esc to stop)";

function log(level: "info" | "warn" | "error", message: string): void {
  invoke("app_log", { level, message: `notes: ${message}` }).catch(() => {});
}

/** "Today 4:25 pm", "Yesterday", "12 Nov" (with the year when it is not this year). */
function editedLabel(ms: number, now = new Date()): string {
  const d = new Date(ms);
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((day(now) - day(d)) / 86_400_000);
  if (days === 0) {
    const h = d.getHours();
    return `Today ${h % 12 || 12}:${String(d.getMinutes()).padStart(2, "0")} ${h < 12 ? "am" : "pm"}`;
  }
  if (days === 1) return "Yesterday";
  const month = d.toLocaleString("en-GB", { month: "short" });
  return `${d.getDate()} ${month}${d.getFullYear() === now.getFullYear() ? "" : ` ${d.getFullYear()}`}`;
}

const ICON_BACK =
  '<svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M10 3L5 8l5 5"/></svg>';
const ICON_TRASH =
  '<svg width="15" height="15" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 4h11M6.5 4V2.5h3V4M4 4l.7 9.5h6.6L12 4M6.8 6.5v4.5M9.2 6.5v4.5"/></svg>';
// Microphone, from Feather (MIT).
const ICON_MIC =
  '<svg width="15" height="15" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2M12 19v4M8 23h8"/></svg>';
const dictateKeys = isMac ? "⌘⇧D" : "Ctrl+Shift+D";

export function mount(el: HTMLElement): void {
  el.innerHTML = `
    <div class="notes-view notes-list-view">
      <div class="toolbar notes-list-top">
        <label class="search-field">${icon("search")}<input class="field" type="search" placeholder="Search notes"
          aria-label="Search notes" aria-controls="notes-rows" autocomplete="off" spellcheck="false" data-autofocus /></label>
        <div class="notes-actions">
          <button class="btn-primary notes-add" type="button"
            title="New note (${isMac ? "⌘" : "Ctrl+"}N)">${icon("pencil")}Type a note</button>
          <button class="btn notes-list-mic" type="button" title="New note by voice">${icon("mic")}Speak a note</button>
        </div>
      </div>
      <div class="scroll" id="notes-rows" role="listbox" aria-label="Notes"></div>
      <div class="undo-bar" role="status" hidden>
        <span>Note deleted</span>
        <button type="button">Undo</button>
      </div>
    </div>
    <div class="notes-view notes-editor-view" hidden>
      <div class="toolbar">
        <button class="icon-btn notes-back" type="button" aria-label="Back to notes" title="Back to notes">${ICON_BACK}</button>
        <span class="hint notes-status" role="status"></span>
        <button class="notes-mic" type="button" aria-pressed="false"
          title="Dictate (${dictateKeys})">${ICON_MIC}<span class="notes-mic-label">Dictate</span></button>
        <span class="notes-divider" aria-hidden="true"></span>
        <button class="icon-btn notes-trash" type="button" aria-label="Delete note" title="Delete note">${ICON_TRASH}</button>
      </div>
      <textarea class="field notes-body" aria-label="Note"
        placeholder="Start typing. The first line becomes the title."></textarea>
      <!-- While the words are written down: two soft placeholder lines above the footer. -->
      <div class="notes-shimmer" aria-hidden="true" hidden><i></i><i></i></div>
    </div>
    <div class="footer">
      <span class="notes-count">Saved automatically</span>
      <span class="notes-voice" hidden><span class="voice-bars" aria-hidden="true" hidden><i></i><i></i><i></i><i></i><i></i></span><span
        class="voice-dots" aria-hidden="true" hidden><i></i><i></i><i></i></span><span
        class="voice-mic" aria-hidden="true" hidden>${icon("mic", 12)}</span><span
        class="voice-mic-off" aria-hidden="true" hidden>${icon("micOff", 12)}</span><span class="notes-voice-text"></span></span>
      <span class="notes-voice-esc" hidden>Esc to stop</span>
      <button class="btn notes-voice-settings" type="button" hidden>Turn on Dictation</button>
    </div>`;

  const $ = <T extends HTMLElement>(sel: string) => el.querySelector<T>(sel)!;
  const listView = $(".notes-list-view");
  const editorView = $(".notes-editor-view");
  const search = $<HTMLInputElement>('input[type="search"]');
  const rowsEl = $("#notes-rows");
  const undoBar = $(".undo-bar");
  const textarea = $<HTMLTextAreaElement>(".notes-body");
  const status = $(".notes-status");
  const countEl = $(".notes-count");

  let notes: NoteSummary[] = [];
  let total = 0;
  let selected = -1;
  let draft: Draft | null = null;
  let saveTimer: number | undefined;
  let saveChain: Promise<void> = Promise.resolve();
  let pending: { id: number; base: number; timer: number } | null = null;
  let refreshToken = 0;

  // ---- List ----

  async function refresh(): Promise<void> {
    const token = ++refreshToken;
    const query = search.value.trim();
    try {
      const [found, all] = await Promise.all([api.list(query), query ? api.list("") : null]);
      if (token !== refreshToken) return;
      const hidden = pending?.id;
      notes = found.filter((n) => n.id !== hidden);
      total = (all ?? found).filter((n) => n.id !== hidden).length;
      selected = notes.length ? Math.min(Math.max(selected, 0), notes.length - 1) : -1;
      renderList();
    } catch (e) {
      if (token !== refreshToken) return;
      rowsEl.innerHTML = "";
      rowsEl.append(emptyState("Could not load notes", String(e)));
    }
    renderCount();
  }

  function renderCount(): void {
    countEl.textContent = `Saved automatically · ${total} ${total === 1 ? "note" : "notes"}`;
  }

  function emptyState(text: string, hint: string): HTMLElement {
    const box = document.createElement("div");
    box.className = "empty";
    const p = document.createElement("p");
    p.textContent = text;
    const h = document.createElement("p");
    h.className = "hint";
    h.textContent = hint;
    box.append(p, h);
    return box;
  }

  /** The next list render follows a search: the rows fade in once. */
  let fadeNext = false;

  function renderList(): void {
    rowsEl.innerHTML = "";
    if (fadeNext) {
      fadeNext = false;
      rowsEl.classList.remove("notes-fade");
      void rowsEl.offsetWidth; // restarts the animation
      rowsEl.classList.add("notes-fade");
    }
    if (!notes.length) {
      const query = search.value.trim();
      rowsEl.append(
        query
          ? emptyState(`No notes match "${query}"`, "Try another word.")
          : emptyState("Write your first note", `Click Type a note, or press ${isMac ? "⌘" : "Ctrl+"}N.`),
      );
      return;
    }
    notes.forEach((note, i) => {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "row notes-row" + (i === selected ? " selected" : "");
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(i === selected));
      row.tabIndex = -1;
      const line = document.createElement("span");
      line.className = "notes-line";
      const title = document.createElement("span");
      title.className = "notes-title";
      title.textContent = note.title || "New note";
      const date = document.createElement("span");
      date.className = "notes-date";
      date.textContent = editedLabel(note.updatedAt);
      line.append(title, date);
      const preview = document.createElement("span");
      preview.className = "notes-preview";
      preview.textContent = note.preview || "No more text";
      row.append(line, preview);
      row.addEventListener("click", () => void openNote(note.id));
      rowsEl.append(row);
    });
  }

  function select(i: number): void {
    if (!notes.length) return;
    selected = Math.min(Math.max(i, 0), notes.length - 1);
    rowsEl.querySelectorAll(".notes-row").forEach((row, j) => {
      row.classList.toggle("selected", j === selected);
      row.setAttribute("aria-selected", String(j === selected));
      if (j === selected) row.scrollIntoView({ block: "nearest" });
    });
  }

  let searchTimer: number | undefined;
  search.addEventListener("input", () => {
    clearTimeout(searchTimer);
    selected = 0;
    fadeNext = true;
    searchTimer = window.setTimeout(() => void refresh(), 120);
  });
  search.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      select(selected + (e.key === "ArrowDown" ? 1 : -1));
    } else if (e.key === "Enter" && selected >= 0 && notes[selected]) {
      e.preventDefault();
      void openNote(notes[selected].id);
    } else if (e.key === "Escape" && search.value) {
      // First Esc clears the search; the next one closes the window (main.ts).
      e.preventDefault();
      search.value = "";
      selected = 0;
      void refresh();
    }
  });
  $(".notes-add").addEventListener("click", () => void newNote());

  // ---- Editor ----

  function showView(editor: boolean): void {
    listView.hidden = editor;
    editorView.hidden = !editor;
    // main.ts focuses [data-autofocus] when the Notes tab is shown again.
    search.toggleAttribute("data-autofocus", !editor);
    textarea.toggleAttribute("data-autofocus", editor);
    status.textContent = "";
    voiceTrouble = false;
    if (!editor) stopDictation(false, "left the note");
    else void refreshOffline();
    renderVoice();
  }

  function openEditor(next: Draft): void {
    draft = next;
    textarea.value = next.body;
    showView(true);
    textarea.focus();
    textarea.setSelectionRange(next.body.length, next.body.length);
    textarea.scrollTop = 0;
  }

  async function openNote(id: number): Promise<void> {
    try {
      const note = await api.get(id);
      if (!note) return void refresh();
      openEditor({ id: note.id, body: note.body, dirty: false, base: note.updatedAt });
    } catch (e) {
      status.textContent = `Could not open: ${e}`;
    }
  }

  async function newNote(): Promise<void> {
    if (draft) {
      if (draft.id === null && !draft.body.trim()) return textarea.focus();
      await closeDraft();
    }
    openEditor({ id: null, body: "", dirty: false, base: 0 });
  }

  /** Queues a save of the draft; saves run one at a time, in order. */
  function save(): Promise<void> {
    clearTimeout(saveTimer);
    const d = draft;
    if (!d) return saveChain;
    saveChain = saveChain.then(async () => {
      if (!d.dirty) return;
      const body = d.body;
      try {
        if (d.id === null) {
          if (!body.trim()) return;
          const made = await api.create();
          d.id = made.id;
          d.base = made.updatedAt;
          // The footer count includes the new note from its first character.
          total += 1;
          renderCount();
        }
        // Changed on another computer meanwhile: the text is now a note of its own.
        const saved = await api.save(d.id, body, d.base);
        d.id = saved.id;
        d.base = saved.updatedAt;
        if (d.body === body) d.dirty = false;
        if (draft === d) status.textContent = "";
      } catch (e) {
        if (draft === d) status.textContent = `Not saved: ${e}`;
      }
    });
    return saveChain;
  }

  /** Saves the open note and leaves the editor. An emptied note is removed (nothing to undo). */
  async function closeDraft(): Promise<void> {
    const d = draft;
    if (!d) return;
    await save();
    draft = null;
    if (d.id !== null && !d.body.trim()) {
      await api.remove(d.id, d.base).catch(() => {});
    }
  }

  async function backToList(): Promise<void> {
    await closeDraft();
    showView(false);
    await refresh();
    search.focus();
  }

  textarea.addEventListener("input", () => {
    if (!draft) return;
    draft.body = textarea.value;
    draft.dirty = true;
    clearTimeout(quietTimer);
    if (voiceTrouble) {
      voiceTrouble = false;
      renderVoice();
    }
    clearTimeout(saveTimer);
    // A new note is created on its first character (so it counts at once); then autosave.
    if (draft.id === null && draft.body.trim()) void save();
    else saveTimer = window.setTimeout(() => void save(), AUTOSAVE_MS);
  });
  $(".notes-back").addEventListener("click", () => void backToList());
  $(".notes-trash").addEventListener("click", () => void deleteDraft());
  // Leaving the window (Esc, click outside, Quit) saves at once.
  window.addEventListener("blur", () => void save());
  document.addEventListener("visibilitychange", () => void save());

  // Sync changed notes (src-tauri/src/sync.rs). The open one follows, unless something typed is not
  // saved yet: then the next save keeps both.
  void listen<{ rows: number[]; moved: [number, number][] }>("notes://changed", (e) => {
    const { rows, moved } = e.payload;
    saveChain = saveChain.then(async () => {
      if (pending && rows.includes(pending.id)) {
        // Edited on another computer while its delete could still be undone: it stays.
        clearTimeout(pending.timer);
        pending = null;
        undoBar.hidden = true;
      }
      const d = draft;
      if (!d) return void refresh();
      const to = moved.find(([from]) => from === d.id)?.[1];
      if (to === undefined && (d.id === null || !rows.includes(d.id))) return;
      const note = await api.get(to ?? d.id!).catch(() => null);
      if (draft !== d) return;
      if (to !== undefined && note) {
        // What was saved here is now in that copy: typing goes on there.
        d.id = to;
        d.base = note.updatedAt;
      }
      if (d.dirty) return;
      if (!note) {
        // Deleted on another computer.
        draft = null;
        showView(false);
        return void refresh();
      }
      d.base = note.updatedAt;
      if (note.body === d.body) return;
      const { selectionStart, selectionEnd, scrollTop } = textarea;
      d.body = textarea.value = note.body;
      textarea.setSelectionRange(selectionStart, selectionEnd);
      textarea.scrollTop = scrollTop;
    });
  });

  // ---- Delete with undo ----

  async function commitPending(): Promise<void> {
    const p = pending;
    if (!p) return;
    clearTimeout(p.timer);
    pending = null;
    undoBar.hidden = true;
    await api.remove(p.id, p.base).catch(() => {});
  }

  async function deleteDraft(): Promise<void> {
    const d = draft;
    if (!d) return;
    clearTimeout(saveTimer);
    await save();
    draft = null;
    if (d.id !== null) {
      await commitPending();
      if (d.body.trim()) {
        pending = { id: d.id, base: d.base, timer: window.setTimeout(() => void commitPending().then(refresh), UNDO_MS) };
        undoBar.hidden = false;
      } else {
        await api.remove(d.id, d.base).catch(() => {});
      }
    }
    showView(false);
    await refresh();
    search.focus();
  }

  undoBar.querySelector("button")!.addEventListener("click", () => {
    if (!pending) return;
    clearTimeout(pending.timer);
    pending = null;
    undoBar.hidden = true;
    void refresh();
    search.focus();
  });

  // ---- Voice to text: the computer's own dictation (Rust: notes.rs notes_dictate) ----
  // Windows: Win+H (Voice typing) types into the textarea; macOS: startDictation:. Autosave
  // picks the text up through the input event. While it may be running (60 s, or until the mic
  // is clicked again or Esc), the popover does not hide when it loses the focus.

  const mic = $<HTMLButtonElement>(".notes-mic");
  const micLabel = $(".notes-mic-label");
  const micDivider = $(".notes-divider");
  const listMic = $<HTMLButtonElement>(".notes-list-mic");
  const voiceHint = $(".notes-voice");
  const voiceText = $(".notes-voice-text");
  const voiceEsc = $(".notes-voice-esc");
  const bars = $(".voice-bars");
  const barEls = [...bars.children] as HTMLElement[];
  const dots = $(".voice-dots");
  const osMic = $(".voice-mic");
  const micOff = $(".voice-mic-off");
  const shimmer = $(".notes-shimmer");
  const voiceSettings = $<HTMLButtonElement>(".notes-voice-settings");
  /** null until notes_dictation_status answers. */
  let voice: { available: boolean; off: boolean } | null = null;
  let dictating = false;
  let dictationTimer: number | undefined;
  /** Fires when nothing was typed for a while after a start. */
  let quietTimer: number | undefined;
  /** Show the "didn't start" hint (a failed start, or no text after one). */
  let voiceTrouble = false;
  /** Settings > Voice to text is on: the mic records in the app, not with the computer's dictation. */
  let offlineOn = false;
  /** The language chosen there ("auto" or a code). */
  let offlineLanguage = "auto";
  /** The current dictation is an offline recording. */
  let offline = false;
  /** An offline recording is being written down. */
  let writing = false;
  /** A start is under way (status check, or the offline microphone opening). */
  let starting = false;
  /** Stop, Esc or closing the note came while the offline microphone was opening. */
  let stopWhileOpening = false;
  let stopReason = "";
  /** Offline: the microphone level since Rust confirmed the recording (null until then). */
  let meter: Meter | null = null;
  let meterTimer: number | undefined;

  function setBars(scales: number[] | null): void {
    barEls.forEach((bar, i) => (bar.style.transform = scales ? `scaleY(${scales[i].toFixed(3)})` : ""));
  }

  /** Offline recording confirmed by Rust: from now on "Listening", the timer and the real level. */
  function meterStart(): void {
    meter = { since: Date.now(), lastEventAt: null, lastSoundAt: null };
    setBars(null);
    clearInterval(meterTimer);
    meterTimer = window.setInterval(renderVoice, 250);
  }

  function meterStop(): void {
    meter = null;
    clearInterval(meterTimer);
    setBars(null);
  }

  // voice.rs sends the peak of each ~100 ms while recording; only that moves the bars.
  void listen<number>("voice://level", (e) => {
    if (!meter) return;
    meter = onLevel(meter, Number(e.payload) || 0, Date.now());
    if (meterState(meter, Date.now()) === "live") setBars(barScales(Number(e.payload) || 0));
    renderVoice();
  });

  // The shortcut is global while voice to text is on, so it reaches Rust, not this page.
  void listen("voice://stop-note", () => stopDictation(true, "shortcut"));

  async function refreshOffline(): Promise<boolean> {
    const s = await api.voiceStatus().catch(() => null);
    offlineOn = !!s?.enabled && s.installed;
    offlineLanguage = s?.language ?? "auto";
    renderVoice();
    return offlineOn;
  }

  function renderVoice(): void {
    const editor = !editorView.hidden;
    countEl.hidden = editor;
    voiceHint.hidden = !editor;
    // The computer's own dictation matters only while voice to text is off in Settings.
    const osOnly = !offlineOn && !offline;
    mic.hidden = osOnly && voice !== null && !voice.available;
    micDivider.hidden = mic.hidden;
    listMic.hidden = mic.hidden;
    mic.setAttribute("aria-pressed", String(dictating));
    mic.classList.toggle("active", dictating);
    micLabel.textContent = dictating ? "Stop" : "Dictate";
    mic.title = dictating ? "Stop dictation (Esc)" : `Dictate (${dictateKeys})`;
    mic.disabled = writing;
    const off = osOnly && voice?.off === true && isMac;
    voiceSettings.hidden = !editor || !off;
    // What sits before the text: live bars (offline, recording), dots (writing), a still mic (the
    // computer's own dictation), or nothing.
    let viz: "bars" | "dots" | "mic" | "micOff" | null = null;
    let esc = false;
    let text: string;
    let tip: string | null = null;
    if (osOnly && voice && !voice.available) {
      text = isMac ? "Dictation isn't available on this Mac" : "Voice typing isn't available on this PC";
    } else if (off) {
      text = "Dictation is off on this Mac";
    } else if (writing) {
      viz = "dots";
      text = "Writing it down…";
    } else if (dictating && offline && !meter) {
      text = "Starting microphone…";
      esc = true;
    } else if (dictating && offline && meter) {
      const now = Date.now();
      const state = meterState(meter, now);
      esc = true;
      if (state === "silent") {
        // Still recording; back to Listening when sound comes (voice-meter.ts).
        viz = "micOff";
        text = NO_SOUND;
        tip = NO_SOUND_TIP;
      } else if (state === "stale") {
        // No level events for a while: never claim "Listening" without proof.
        viz = "bars";
        text = "Microphone…";
      } else {
        viz = "bars";
        text = `Listening · ${clock(now - meter.since)}`;
      }
      // Bars move only with real level events: flat while stale or silent.
      if (state !== "live") setBars(null);
    } else if (offlineOn) {
      text = offlineLanguage === "auto" ? "Speak in any language" : `Speak in ${languageName(offlineLanguage)}`;
    } else if (voiceTrouble) {
      text = DICTATION_TROUBLE;
    } else if (dictating) {
      viz = "mic";
      text = OS_DICTATION_ON;
    } else {
      text = "Speak in English, 中文 or 廣東話 (uses your computer's dictation)";
    }
    voiceHint.classList.toggle("warn", voiceTrouble);
    bars.hidden = viz !== "bars";
    dots.hidden = viz !== "dots";
    osMic.hidden = viz !== "mic";
    micOff.hidden = viz !== "micOff";
    voiceEsc.hidden = !editor || !esc;
    shimmer.hidden = !editor || !writing;
    if (voiceText.textContent !== text) voiceText.textContent = text;
    voiceHint.title = tip ?? text;
  }

  /** end: the user stopped it (mic or Esc), so the computer's dictation is ended too.
   *  reason: why it stopped, for the log. */
  function stopDictation(end = false, reason = end ? "stopped by the user" : "stopped"): void {
    clearTimeout(dictationTimer);
    clearTimeout(quietTimer);
    if (!dictating) return;
    if (offline) {
      // Still opening the microphone: startOffline calls it off once notes_dictate answers.
      if (starting) {
        stopWhileOpening = true;
        stopReason = reason;
        return;
      }
      // Every way out keeps the words: Stop, Esc, 120 s, leaving the note, the window hidden.
      void finishOffline(reason);
      return;
    }
    dictating = false;
    log("info", end ? "dictation stopped by the user" : "dictation stopped");
    api.dictationStop(end).catch(() => {});
    renderVoice();
  }

  async function startDictation(): Promise<void> {
    if (!draft || editorView.hidden || (voice?.available === false && !offlineOn)) return;
    // One start at a time: a double click or Ctrl+Shift+D while a start is under way does nothing.
    if (writing || starting || dictating) return;
    // Focus the note at the cursor (the click on the mic must not move it).
    const { selectionStart, selectionEnd } = textarea;
    textarea.focus();
    textarea.setSelectionRange(selectionStart, selectionEnd);
    voiceTrouble = false;
    // Dictation types into whatever has the focus: never start it unless it is the note.
    if (document.activeElement !== textarea) {
      log("warn", "dictation not started: the note does not have the focus");
      status.textContent = "Click in the note, then try again";
      renderVoice();
      return;
    }
    starting = true;
    let useOffline = false;
    try {
      useOffline = await refreshOffline();
    } finally {
      starting = false;
    }
    if (!draft || editorView.hidden || dictating) return;
    if (useOffline) return startOffline();
    dictating = true;
    renderVoice();
    log("info", "dictation requested");
    clearTimeout(dictationTimer);
    dictationTimer = window.setTimeout(() => {
      if (!offline) stopDictation(false, "60 s limit");
    }, DICTATION_MS);
    try {
      const started = await api.dictate();
      textarea.focus();
      if (started && dictating) {
        clearTimeout(quietTimer);
        quietTimer = window.setTimeout(() => {
          if (!dictating) return;
          log("warn", "dictation: no text yet");
          voiceTrouble = true;
          renderVoice();
        }, DICTATION_QUIET_MS);
      }
      if (!started) {
        // macOS: nothing took startDictation:, so dictation is most likely off.
        voice = { available: true, off: true };
        log("warn", "dictation did not start (off in System Settings?)");
        if (!offline) stopDictation(false, "did not start");
      }
    } catch (e) {
      log("error", `dictation failed: ${e}`);
      status.textContent = `Could not start dictation: ${e}`;
      // Not when our window was not in front (notes.rs): the status line already says so.
      voiceTrouble = !String(e).includes("not the window in front");
      // Never ends an offline recording (the OS path only stops its own dictation).
      if (!offline) stopDictation(false, "start failed");
    }
    renderVoice();
  }

  // ---- Offline voice to text (Rust: voice.rs) ----
  // notes_dictate starts recording; Stop, Esc or 120 s stop it, voice_stop writes it down on a
  // background thread and the text goes in at the cursor (the input event runs autosave).

  async function startOffline(): Promise<void> {
    const d = draft;
    if (!d || editorView.hidden) return;
    offline = true;
    dictating = true;
    starting = true;
    stopWhileOpening = false;
    status.textContent = "";
    renderVoice();
    log("info", "offline voice to text: start");
    let failed: unknown = null;
    try {
      await api.dictate();
    } catch (e) {
      failed = e ?? "unknown error";
    } finally {
      starting = false;
    }
    if (failed === null && (stopWhileOpening || draft !== d || editorView.hidden)) {
      // Stop, Esc or closing the note came while the microphone was opening.
      cancelOffline(`while the microphone was opening: ${stopWhileOpening ? stopReason : "the note changed"}`);
      return;
    }
    if (failed !== null) {
      const e = failed;
      log("error", `offline voice to text: ${e}`);
      status.textContent = String(e);
      dictating = false;
      offline = false;
      meterStop();
      api.dictationStop(false).catch(() => {});
      renderVoice();
      return;
    }
    meterStart();
    renderVoice();
    clearTimeout(dictationTimer);
    dictationTimer = window.setTimeout(() => void finishOffline("120 s limit"), OFFLINE_MAX_MS);
  }

  /** Only for a recording stopped while the microphone was still opening (nothing to keep). */
  function cancelOffline(reason: string): void {
    dictating = false;
    offline = false;
    meterStop();
    log("info", `offline voice to text: cancelled (${reason})`);
    api.voiceCancel().catch(() => {});
    api.dictationStop(false).catch(() => {});
    renderVoice();
  }

  async function finishOffline(reason: string): Promise<void> {
    if (!offline || !dictating) return;
    clearTimeout(dictationTimer);
    dictating = false;
    meterStop();
    writing = true;
    renderVoice();
    log("info", `offline voice to text: stop (${reason})`);
    const d = draft;
    try {
      const text = await api.voiceStop();
      if (d && draft === d && !editorView.hidden) {
        insertAtCursor(text);
        log("info", `offline voice to text: inserted ${text.length} characters`);
      } else if (d) {
        await keepInNote(d, text);
      }
    } catch (e) {
      log("error", `offline voice to text: ${e}`);
      if (draft === d) status.textContent = String(e);
    } finally {
      writing = false;
      offline = false;
      api.dictationStop(false).catch(() => {});
      renderVoice();
    }
  }

  /** The note was left while its words were being written down: add them to the end of that
   *  note (a new note if it was empty and so never saved, or has been removed). */
  async function keepInNote(d: Draft, text: string): Promise<void> {
    try {
      await saveChain;
      const note = d.id === null ? null : await api.get(d.id);
      const { id, updatedAt } = note ?? (await api.create());
      const body = note ? note.body : "";
      const gap = body && !/\s$/.test(body) ? " " : "";
      await api.save(id, body + gap + text, updatedAt);
      log("info", `offline voice to text: the note was left; ${text.length} characters added to note ${id}`);
      if (!draft) void refresh();
    } catch (e) {
      log("error", `offline voice to text: could not keep the text: ${e}`);
    }
  }

  /** Puts text at the cursor (replacing a selection), with a space before it when needed. */
  function insertAtCursor(text: string): void {
    const start = textarea.selectionStart;
    const end = textarea.selectionEnd;
    const before = textarea.value.slice(0, start);
    const gap = before && !/\s$/.test(before) ? " " : "";
    textarea.focus();
    textarea.setRangeText(gap + text, start, end, "end");
    textarea.dispatchEvent(new Event("input", { bubbles: true }));
  }

  function toggleDictation(): void {
    if (writing) return;
    if (dictating) stopDictation(true, "Stop clicked");
    else void startDictation();
  }

  // Offline recording keeps going when the popover loses the focus (notes.rs keeps it open).
  // Hidden another way (tray icon, shortcut) or another tab chosen: stop and keep the words.
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && offline && dictating) stopDictation(true, "window hidden");
  });
  new MutationObserver(() => {
    if (el.hidden && offline && dictating) stopDictation(true, "switched tab");
  }).observe(el, { attributes: true, attributeFilter: ["hidden"] });

  // Keep the textarea's focus and cursor when the mic is clicked.
  mic.addEventListener("mousedown", (e) => e.preventDefault());
  mic.addEventListener("click", toggleDictation);
  // List: a new note, then dictation through the same path as the editor mic.
  listMic.addEventListener("click", () => {
    log("info", "new note by voice");
    void newNote().then(startDictation);
  });
  voiceSettings.addEventListener("click", () => {
    log("info", "open Keyboard settings (Turn on Dictation)");
    invoke("shell_open_url", { url: DICTATION_SETTINGS_URL }).catch((e) => log("error", `open settings: ${e}`));
  });
  api
    .dictationStatus()
    .then((s) => {
      voice = s;
      if (!s.available) log("warn", isMac ? "dictation not available" : "voice typing not available on this PC");
      renderVoice();
    })
    .catch(() => {});
  void refreshOffline();
  renderVoice();

  // Cmd+N (Ctrl+N on Windows) makes a new note while the Notes tab is showing.
  // Cmd+Shift+D (Ctrl+Shift+D) starts or stops dictation while a note is open; Esc stops it.
  document.addEventListener("keydown", (e) => {
    if (el.hidden || e.defaultPrevented) return;
    const cmd = isMac ? e.metaKey : e.ctrlKey;
    if (cmd && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "n") {
      e.preventDefault();
      void newNote();
    } else if (cmd && e.shiftKey && !e.altKey && e.key.toLowerCase() === "d" && !editorView.hidden) {
      e.preventDefault();
      toggleDictation();
    } else if (e.key === "Escape" && (dictating || writing)) {
      // The first Esc stops dictation; the next one closes the window (main.ts).
      e.preventDefault();
      if (dictating) stopDictation(true, "Esc");
    }
  });

  void refresh();
}
