// Prompts feature. Called once, the first time the Prompts tab is shown.
// List (search, tag filters, rows: click copies) and editor (name, text, tags, autosave). The
// rules for tags, search and order are in logic.ts; Rust (prompts.rs) stores.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { icon } from "../../icons";
import { addTags, allTags, filterTags, isBlank, rowText, suggest, visible, type Prompt } from "./logic";
import "./prompts.css";

/** The prompt open in the editor. id is null until the first save creates it. */
interface Draft {
  id: number | null;
  name: string;
  body: string;
  tags: string[];
  pinned: boolean;
  dirty: boolean;
  /** As loaded or last saved: Rust sees by it that sync changed the prompt since. */
  updatedAt: number;
}

const AUTOSAVE_MS = 400;
const UNDO_MS = 5000;
/** HL Desk pinned open: how long "Copied. Click your app, then Ctrl+V" shows (else it hides at once). */
const COPIED_PINNED_MS = 1500;
const ERROR_MS = 2500;
const isMac = navigator.userAgent.includes("Mac");
const mod = isMac ? "⌘" : "Ctrl+";

const api = {
  list: () => invoke<Prompt[]>("prompts_list"),
  save: (d: Draft) =>
    invoke<{ id: number; updatedAt: number }>("prompts_save", { id: d.id, base: d.updatedAt, name: d.name, body: d.body, tags: d.tags }),
  pin: (id: number, pinned: boolean) => invoke<void>("prompts_pin", { id, pinned }),
  /** base: the updatedAt the person saw. False: changed on another computer since, so it stays. */
  remove: (id: number, base: number) => invoke<boolean>("prompts_delete", { id, base }),
  copy: (id: number) => invoke<void>("prompts_copy", { id }),
};

const PIN_ICON =
  '<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M6 2h4l-.5 4 2.5 2.5V10H8.6v4h-1.2v-4H4V8.5L6.5 6z" fill="none" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/></svg>';
const X_ICON =
  '<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>';
const BACK_ICON =
  '<svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M10 3L5 8l5 5"/></svg>';
const TRASH_ICON =
  '<svg width="15" height="15" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 4h11M6.5 4V2.5h3V4M4 4l.7 9.5h6.6L12 4M6.8 6.5v4.5M9.2 6.5v4.5"/></svg>';

/** A key that belongs to an input method (choosing Chinese characters). Safari ends the composition
 *  before the Enter that ends it arrives, so there only the key code (229) tells. */
const composing = (e: KeyboardEvent) => e.isComposing || e.keyCode === 229;

function make<K extends keyof HTMLElementTagNameMap>(tag: K, cls: string, text = ""): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  e.className = cls;
  e.textContent = text;
  return e;
}

export function mount(el: HTMLElement): void {
  el.innerHTML = `
    <div class="pr-view pr-list-view">
      <div class="toolbar">
        <label class="search-field">${icon("search")}<input class="field pr-search" type="search" placeholder="Search prompts"
          aria-label="Search prompts" aria-controls="pr-rows" autocomplete="off" spellcheck="false" data-autofocus /></label>
        <button class="btn-primary pr-new" type="button" title="New prompt (${mod}N)">${icon("plus")}New prompt</button>
      </div>
      <div class="pr-chips" role="group" aria-label="Filter by tag" hidden></div>
      <ul class="scroll" id="pr-rows" role="listbox" aria-label="Prompts"></ul>
      <div class="undo-bar" role="status" hidden><span>Prompt deleted</span><button type="button">Undo</button></div>
      <div class="toast" role="status" hidden></div>
      <div class="footer"><span>Click to copy · ${mod}P pin · ${mod}E edit</span><span class="pr-count"></span></div>
    </div>
    <div class="pr-view pr-editor-view" hidden>
      <div class="toolbar">
        <button class="icon-btn pr-back" type="button" aria-label="Back to prompts" title="Back to prompts (Esc)">${BACK_ICON}</button>
        <span class="hint pr-status" role="status"></span>
        <button class="icon-btn pr-pin" type="button" aria-label="Pin to the top" title="Pin to the top (${mod}P)" aria-pressed="false">${PIN_ICON}</button>
        <button class="icon-btn pr-trash" type="button" aria-label="Delete prompt" title="Delete prompt">${TRASH_ICON}</button>
      </div>
      <div class="pr-form">
        <input class="field pr-name" type="text" aria-label="Name" placeholder="Name (optional)" autocomplete="off" />
        <textarea class="field pr-body" aria-label="Prompt" placeholder="Type or paste your prompt"></textarea>
        <div class="field pr-tagbox">
          <input class="pr-tag-input" type="text" aria-label="Add a tag" autocomplete="off" spellcheck="false" />
        </div>
        <div class="pr-suggest" role="group" aria-label="Tags you use" hidden></div>
      </div>
      <div class="footer"><span>Saved automatically</span><button class="btn-primary pr-done" type="button">Done</button></div>
    </div>`;

  const $ = <T extends HTMLElement>(sel: string) => el.querySelector<T>(sel)!;
  const listView = $(".pr-list-view");
  const editorView = $(".pr-editor-view");
  const search = $<HTMLInputElement>(".pr-search");
  const chipsEl = $(".pr-chips");
  const rowsEl = $("#pr-rows");
  const undoBar = $(".undo-bar");
  const toast = $(".toast");
  const nameEl = $<HTMLInputElement>(".pr-name");
  const bodyEl = $<HTMLTextAreaElement>(".pr-body");
  const tagBox = $(".pr-tagbox");
  const tagInput = $<HTMLInputElement>(".pr-tag-input");
  const suggestEl = $(".pr-suggest");
  const status = $(".pr-status");
  const pinBtn = $<HTMLButtonElement>(".pr-pin");

  /** Every stored prompt, without the deleted ones. */
  let prompts: Prompt[] = [];
  /** Why the prompts could not be read ("" when they were). */
  let loadError = "";
  /** What the list shows now. */
  let shown: Prompt[] = [];
  let selected = 0;
  /** Tags chosen as filters. */
  let chosen: string[] = [];
  /** All tag filters are shown, not only the first two lines. */
  let moreTags = false;
  let draft: Draft | null = null;
  /** The open prompt's name and text as last written: when it was opened, and after every edit that
   *  adds something. Deleting text leaves it as it was, for the Undo of an emptied prompt. */
  let written = { name: "", body: "" };
  let saveTimer: number | undefined;
  let saveChain: Promise<void> = Promise.resolve();
  /** Deleted, with Undo still offered: all of them come back together. lost: drafts that could
   *  not be saved when they were deleted, so Undo opens them again. */
  let pending: { ids: number[]; lost: Draft[]; timer: number | undefined } | null = null;
  /** Deleted here: never listed, also while the store is still removing them. */
  const gone = new Map<number, number>(); // id -> updatedAt as the person saw it
  let toastTimer: number | undefined;

  function log(message: string): void {
    invoke("app_log", { level: "error", message: `prompts: ${message}` }).catch(() => {});
  }

  function showToast(text: string, ms: number): void {
    clearTimeout(toastTimer);
    toast.textContent = text;
    toast.hidden = false;
    toastTimer = window.setTimeout(() => (toast.hidden = true), ms);
  }

  // ---- List ----

  async function refresh(): Promise<void> {
    try {
      const all = await api.list();
      prompts = all.filter((p) => !gone.has(p.id));
      loadError = "";
    } catch (e) {
      log(`could not load: ${e}`);
      loadError = String(e);
    }
    // A tag no prompt has any more cannot stay a filter.
    const tags = allTags(prompts);
    chosen = chosen.filter((t) => tags.includes(t));
    render();
  }

  function render(): void {
    shown = visible(prompts, search.value, chosen);
    selected = Math.max(0, Math.min(selected, shown.length - 1));
    renderChips();
    renderRows();
    const n = prompts.length;
    $(".pr-count").textContent = shown.length < n ? `${shown.length} of ${n}` : `${n} ${n === 1 ? "prompt" : "prompts"}`;
  }

  function chip(label: string, on: boolean, click: () => void): HTMLButtonElement {
    const b = make("button", "pr-chip", label);
    b.type = "button";
    b.setAttribute("aria-pressed", String(on));
    b.addEventListener("click", click);
    return b;
  }

  function setChosen(tags: string[]): void {
    chosen = tags;
    selected = 0;
    render();
    search.focus();
  }

  function renderChips(): void {
    const tags = filterTags(prompts, chosen);
    chipsEl.hidden = tags.length === 0;
    chipsEl.replaceChildren(
      chip("All", chosen.length === 0, () => setChosen([])),
      ...tags.map((t) => {
        const on = chosen.includes(t);
        return chip(t, on, () => setChosen(on ? chosen.filter((c) => c !== t) : [...chosen, t]));
      }),
    );
    foldChips();
  }

  /** Keeps the filters to two lines, with "+N" for the rest. Chosen ones always stay. */
  function foldChips(): void {
    const chips = [...chipsEl.children] as HTMLElement[];
    if (chipsEl.hidden || !chips.length || !chips[0].offsetHeight) return;
    const lines = () => new Set(([...chipsEl.children] as HTMLElement[]).filter((c) => !c.hidden).map((c) => c.offsetTop)).size;
    if (lines() <= 2) return;
    const more = chip("Less", false, () => {
      moreTags = !moreTags;
      render();
    });
    more.removeAttribute("aria-pressed");
    more.setAttribute("aria-expanded", String(moreTags));
    more.classList.add("pr-more");
    chipsEl.append(more);
    if (moreTags) return;
    let hidden = 0;
    for (const c of chips.slice(1).reverse()) {
      if (c.getAttribute("aria-pressed") === "true") continue;
      c.hidden = true;
      more.textContent = `+${++hidden}`;
      more.setAttribute("aria-label", `Show ${hidden} more tags`);
      if (lines() <= 2) break;
    }
  }

  function emptyState(text: string, hint: string): HTMLElement {
    const box = make("li", "empty");
    box.append(make("p", "", text), make("p", "hint", hint));
    return box;
  }

  function iconButton(html: string, label: string, cls: string, click: () => void): HTMLButtonElement {
    const b = make("button", `icon-btn pr-icon ${cls}`);
    b.type = "button";
    b.tabIndex = -1;
    b.title = label;
    b.setAttribute("aria-label", label);
    b.innerHTML = html;
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      click();
    });
    return b;
  }

  function renderRows(): void {
    if (loadError) {
      rowsEl.replaceChildren(emptyState("Could not load your prompts", loadError));
      return;
    }
    if (!shown.length) {
      rowsEl.replaceChildren(
        prompts.length
          ? emptyState("No prompts match", "Try another word or tag.")
          : emptyState("Save your first prompt", `Click New prompt, or press ${mod}N.`),
      );
      return;
    }
    rowsEl.replaceChildren(
      ...shown.map((p, i) => {
        const row = make("li", "row pr-row");
        row.setAttribute("role", "option");
        row.setAttribute("aria-selected", String(i === selected));
        const { title, preview } = rowText(p);
        row.title = p.body.length > 500 ? `${p.body.slice(0, 500)}...` : p.body;
        const line = make("span", "pr-line");
        const actions = make("span", "pr-actions");
        const pin = iconButton(PIN_ICON, p.pinned ? "Unpin" : `Pin to the top (${mod}P)`, "pr-row-pin", () => void togglePin(p));
        pin.setAttribute("aria-pressed", String(p.pinned));
        actions.append(
          iconButton(icon("pencil"), `Edit (${mod}E)`, "", () => openEditor({ ...p, dirty: false })),
          iconButton(X_ICON, "Delete", "pr-del", () => void remove(p)),
          pin,
        );
        line.append(make("span", "pr-title", title), actions);
        row.append(line);
        if (preview) row.append(make("span", "pr-preview", preview));
        if (p.tags.length) {
          const tags = make("span", "pr-tags");
          tags.append(...p.tags.map((t) => make("span", "pr-tag", t)));
          row.append(tags);
        }
        row.addEventListener("click", () => void copy(p));
        row.addEventListener("mousemove", () => select(i));
        return row;
      }),
    );
  }

  function select(i: number): void {
    if (i === selected || i < 0 || i >= shown.length) return;
    rowsEl.children[selected]?.setAttribute("aria-selected", "false");
    selected = i;
    rowsEl.children[i]?.setAttribute("aria-selected", "true");
    rowsEl.children[i]?.scrollIntoView({ block: "nearest" });
  }

  /** Copies the whole text. HL Desk then hides, so Ctrl+V goes to the user's app; pinned open, it
   *  stays and says so. */
  async function copy(p: Prompt): Promise<void> {
    try {
      await api.copy(p.id);
    } catch (e) {
      return showToast(String(e), ERROR_MS);
    }
    if (document.body.dataset.pinned === "true") {
      showToast(`Copied. Click your app, then ${isMac ? "⌘V" : "Ctrl+V"}`, COPIED_PINNED_MS);
    } else {
      getCurrentWindow().hide().catch(() => {});
    }
  }

  async function togglePin(p: Prompt): Promise<void> {
    await api.pin(p.id, !p.pinned).catch((e) => showToast(`Could not pin: ${e}`, ERROR_MS));
    await refresh();
    // Keep the same prompt selected where it moved to.
    selected = Math.max(0, shown.findIndex((s) => s.id === p.id));
    renderRows();
    rowsEl.children[selected]?.scrollIntoView({ block: "nearest" });
  }

  function resetList(): void {
    search.value = "";
    chosen = [];
    moreTags = false;
    selected = 0;
  }

  // ---- Delete with undo: hidden at once, deleted for real after 5 s ----

  async function commitPending(): Promise<void> {
    const p = pending;
    if (!p) return;
    clearTimeout(p.timer);
    pending = null;
    undoBar.hidden = true;
    for (const id of p.ids) await drop(id);
  }

  /** Removes a prompt from the store; one that could not be removed is listed again. */
  async function drop(id: number): Promise<void> {
    try {
      const base = gone.get(id);
      if (base === undefined) return;
      if (await api.remove(id, base)) return;
      // Changed on another computer meanwhile: it stays.
      gone.delete(id);
      await refresh();
    } catch (e) {
      log(`could not delete: ${e}`);
      gone.delete(id);
      showToast(`Could not delete: ${e}`, ERROR_MS);
      await refresh();
    }
  }

  /** Starts the 5 s again. While the editor is open the bar cannot be seen, so the time waits. */
  function holdUndo(run: boolean): void {
    if (!pending) return;
    clearTimeout(pending.timer);
    pending.timer = run && !draft ? window.setTimeout(() => void commitPending(), UNDO_MS) : undefined;
  }

  /** Another delete within the 5 s joins the first, and Undo brings all of them back. */
  async function remove(p: { id: number | null; updatedAt: number }, lost: Draft | null = null): Promise<void> {
    pending ??= { ids: [], lost: [], timer: undefined };
    if (p.id !== null && !gone.has(p.id)) {
      gone.set(p.id, p.updatedAt);
      pending.ids.push(p.id);
    }
    if (lost) pending.lost.push(lost);
    const n = pending.ids.length;
    undoBar.querySelector("span")!.textContent = n > 1 ? `${n} prompts deleted` : "Prompt deleted";
    undoBar.hidden = false;
    holdUndo(true);
    await refresh();
  }

  // The bar stays while the pointer is on it, so a slow click on Undo still lands.
  undoBar.addEventListener("pointerenter", () => holdUndo(false));
  undoBar.addEventListener("pointerleave", () => holdUndo(true));
  undoBar.querySelector("button")!.addEventListener("click", () => {
    const p = pending;
    if (!p) return;
    clearTimeout(p.timer);
    for (const id of p.ids) gone.delete(id);
    // One editor: the last unsaved draft opens, any other stays on offer.
    const lost = p.lost.pop();
    pending = p.lost.length ? { ids: [], lost: p.lost, timer: undefined } : null;
    undoBar.hidden = !pending;
    void refresh();
    if (lost) openEditor(lost);
    else search.focus();
  });

  // ---- Editor ----

  function showView(editor: boolean): void {
    listView.hidden = editor;
    editorView.hidden = !editor;
    // main.ts focuses [data-autofocus] when the Prompts tab is shown again.
    search.toggleAttribute("data-autofocus", !editor);
    bodyEl.toggleAttribute("data-autofocus", editor);
    holdUndo(true);
    status.textContent = "";
  }

  function openEditor(next: Draft): void {
    draft = next;
    written = { name: next.name, body: next.body };
    nameEl.value = next.name;
    bodyEl.value = next.body;
    tagInput.value = "";
    renderTags();
    renderPin();
    showView(true);
    bodyEl.focus();
    bodyEl.setSelectionRange(next.body.length, next.body.length);
    bodyEl.scrollTop = 0;
  }

  /** A new prompt starts with the tags chosen as filters, so it shows in the list you came from. */
  function newPrompt(): void {
    openEditor({ id: null, name: "", body: "", tags: [...chosen], pinned: false, dirty: false, updatedAt: 0 });
  }

  function renderPin(): void {
    pinBtn.setAttribute("aria-pressed", String(draft?.pinned ?? false));
  }

  function renderTags(): void {
    if (!draft) return;
    for (const t of tagBox.querySelectorAll(".pr-tag")) t.remove();
    for (const t of draft.tags) {
      const tag = make("span", "pr-tag", t);
      const x = make("button", "pr-tag-x");
      x.type = "button";
      // Tab goes from the text straight to the tag field; there Backspace removes the last tag.
      x.tabIndex = -1;
      x.innerHTML = X_ICON;
      x.setAttribute("aria-label", `Remove tag ${t}`);
      x.addEventListener("click", () => {
        setTags(draft!.tags.filter((o) => o !== t));
        tagInput.focus();
      });
      tag.append(x);
      tagInput.before(tag);
    }
    tagInput.placeholder = draft.tags.length ? "Add a tag" : "Add tags, press Enter after each";
    renderSuggest();
  }

  function renderSuggest(): void {
    if (!draft) return;
    const found = suggest(allTags(prompts), draft.tags, tagInput.value).slice(0, 12);
    suggestEl.hidden = found.length === 0;
    suggestEl.replaceChildren(
      ...found.map((t) => {
        const b = make("button", "pr-chip", t);
        b.type = "button";
        b.setAttribute("aria-label", `Add tag ${t}`);
        // Keep the focus in the tag field: leaving it would first add the half-typed word.
        b.addEventListener("mousedown", (e) => e.preventDefault());
        b.addEventListener("click", () => {
          tagInput.value = "";
          setTags([...draft!.tags, t]);
          tagInput.focus();
        });
        return b;
      }),
    );
  }

  function setTags(tags: string[]): void {
    if (!draft) return;
    draft.tags = tags;
    changed();
    renderTags();
  }

  /** What is typed in the tag field becomes a tag (Enter, a comma, or leaving the field). */
  function commitTag(): void {
    if (!draft || !tagInput.value.trim()) return;
    const typed = tagInput.value;
    tagInput.value = "";
    setTags(addTags(draft.tags, typed, allTags(prompts)));
  }

  function changed(): void {
    if (!draft) return;
    draft.dirty = true;
    clearTimeout(saveTimer);
    saveTimer = window.setTimeout(() => void save(), AUTOSAVE_MS);
  }

  /** Queues a save of the draft; saves run one at a time, in order. False: it could not be saved.
   *  An emptied prompt is not stored: closing the editor deletes it (deleteEmptied). */
  async function save(): Promise<boolean> {
    clearTimeout(saveTimer);
    const d = draft;
    if (!d) return true;
    saveChain = saveChain.then(async () => {
      if (!d.dirty || isBlank(d)) return;
      d.dirty = false;
      try {
        const isNew = d.id === null;
        // Changed on another computer meanwhile: the text is now a prompt of its own.
        const saved = await api.save(d);
        d.id = saved.id;
        d.updatedAt = saved.updatedAt;
        if (isNew && d.pinned) await api.pin(d.id, true);
        if (draft === d) status.textContent = "";
      } catch (e) {
        d.dirty = true;
        log(`could not save: ${e}`);
        if (draft === d) status.textContent = `Not saved: ${e}`;
      }
    });
    await saveChain;
    return !d.dirty || isBlank(d);
  }

  /** An emptied prompt is deleted. Its last written text goes back in the store first (autosave may
   *  have caught it half emptied), so Undo brings that back. */
  async function deleteEmptied(d: Draft): Promise<void> {
    if (!isBlank(written)) {
      const before = { ...d, ...written };
      // Changed on another computer meanwhile: that stays, and ours is a prompt of its own by now.
      const saved = await api.save(before).catch((e) => log(`could not restore an emptied prompt: ${e}`));
      if (saved) Object.assign(d, { id: saved.id, updatedAt: saved.updatedAt });
    }
    await remove(d);
  }

  /** Saves and goes back to the list. When it cannot be saved the editor stays, with its text. */
  async function closeEditor(): Promise<void> {
    commitTag();
    const d = draft;
    if (!d || !(await save()) || draft !== d) return;
    draft = null;
    showView(false);
    if (d.id !== null && isBlank(d)) await deleteEmptied(d);
    else await refresh();
    const at = shown.findIndex((p) => p.id === d.id);
    if (at < 0 && d.id !== null && !isBlank(d)) {
      // The search or filter hides what was just saved: show the whole list, so it is seen.
      resetList();
      render();
    }
    select(Math.max(0, shown.findIndex((p) => p.id === d.id)));
    search.focus();
  }

  async function deleteDraft(): Promise<void> {
    const d = draft;
    if (!d) return;
    const saved = await save();
    if (draft !== d) return;
    draft = null;
    showView(false);
    if (d.id === null && saved) await refresh();
    else if (d.id !== null && isBlank(d)) await deleteEmptied(d);
    else await remove(d, saved ? null : d);
    search.focus();
  }

  async function toggleDraftPin(): Promise<void> {
    const d = draft;
    if (!d) return;
    d.pinned = !d.pinned;
    renderPin();
    // After any save under way: a new prompt is pinned as it is created.
    await saveChain;
    if (d.id !== null) await api.pin(d.id, d.pinned).catch((e) => (status.textContent = `Could not pin: ${e}`));
  }

  function edited(e: Event): void {
    if (!draft) return;
    draft.name = nameEl.value;
    draft.body = bodyEl.value;
    if (!(e as InputEvent).inputType?.startsWith("delete") && !isBlank(draft)) {
      written = { name: draft.name, body: draft.body };
    }
    changed();
  }
  nameEl.addEventListener("input", edited);
  nameEl.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" || composing(e)) return;
    e.preventDefault();
    bodyEl.focus();
  });
  bodyEl.addEventListener("input", edited);
  // isComposing: Enter and commas typed while choosing Chinese characters belong to the keyboard.
  const tagTyped = () => (/[,，、]/.test(tagInput.value) ? commitTag() : renderSuggest());
  tagInput.addEventListener("input", (e) => {
    if ((e as InputEvent).isComposing) renderSuggest();
    else tagTyped();
  });
  tagInput.addEventListener("compositionend", tagTyped);
  tagInput.addEventListener("keydown", (e) => {
    if (composing(e)) return;
    if (e.key === "Enter" && tagInput.value.trim()) {
      e.preventDefault();
      e.stopPropagation();
      commitTag();
    } else if (e.key === "Backspace" && !tagInput.value && draft?.tags.length) {
      setTags(draft.tags.slice(0, -1));
    }
  });
  // Leaving the field adds the tag; leaving the whole window does not (the word may be half typed).
  tagInput.addEventListener("blur", () => {
    if (document.hasFocus()) commitTag();
  });
  tagBox.addEventListener("click", (e) => {
    if (e.target === tagBox) tagInput.focus();
  });
  pinBtn.addEventListener("click", () => void toggleDraftPin());
  $(".pr-back").addEventListener("click", () => void closeEditor());
  $(".pr-done").addEventListener("click", () => void closeEditor());
  $(".pr-trash").addEventListener("click", () => void deleteDraft());
  $(".pr-new").addEventListener("click", newPrompt);
  search.addEventListener("input", () => {
    selected = 0;
    render();
  });
  // Leaving the window (click outside, Quit) saves at once.
  window.addEventListener("blur", () => void save());
  document.addEventListener("visibilitychange", () => void save());

  // ---- Keyboard ----

  // Capture phase: main.ts also listens on the document, and its Esc hides the window.
  document.addEventListener("keydown", (e) => {
    if (el.hidden || composing(e) || document.querySelector(".sheet:not([hidden]), .welcome:not([hidden])")) return;
    const cmd = (isMac ? e.metaKey : e.ctrlKey) && !e.shiftKey && !e.altKey;
    const key = e.key.toLowerCase();
    const run = (f: () => unknown) => {
      e.preventDefault();
      void f();
    };
    if (draft) {
      if (e.key === "Escape" || (cmd && e.key === "Enter")) run(closeEditor);
      else if (cmd && key === "p") run(toggleDraftPin);
      else if (cmd && key === "n") run(() => closeEditor().then(() => draft ?? newPrompt()));
      return;
    }
    const item = shown[selected];
    if (cmd && key === "n") run(newPrompt);
    else if (e.key === "Escape" && (search.value || chosen.length)) {
      // The first Esc clears the search and filters; the next one closes the window (main.ts).
      run(() => {
        resetList();
        render();
      });
    } else if (cmd && (key === "p" || key === "e") && !item) e.preventDefault(); // not the browser's Print
    else if (!item) return;
    else if (e.key === "ArrowDown") run(() => select(selected + 1));
    else if (e.key === "ArrowUp") run(() => select(selected - 1));
    else if (e.key === "Enter" && !(e.target instanceof HTMLButtonElement)) run(() => (e.repeat ? undefined : copy(item)));
    else if (cmd && key === "p") run(() => togglePin(item));
    else if (cmd && key === "e") run(() => openEditor({ ...item, dirty: false }));
    else if ((e.key === "Delete" || (cmd && e.key === "Backspace")) && !search.value) {
      // A held key deletes one, not the whole list.
      run(() => (e.repeat ? undefined : remove(item)));
    }
  }, true);

  // Window shown again: a fresh list, as in Clipboard. Pinned open or in the editor it stays as it
  // was: the user only went to another app and back.
  void getCurrentWindow().onFocusChanged(({ payload: focused }) => {
    if (!focused) {
      // The pointer may have been on the undo bar, which stops its timer.
      holdUndo(true);
      return;
    }
    if (draft || document.body.dataset.pinned === "true") return;
    toast.hidden = true;
    resetList();
    if (!el.hidden) search.focus();
    void refresh();
  });
  // Sync changed prompts (src-tauri/src/sync.rs). The open one follows, unless something typed is
  // not saved yet: then the next save keeps both.
  void listen<{ rows: number[]; moved: [number, number][] }>("prompts://changed", (e) => {
    const { rows, moved } = e.payload;
    saveChain = saveChain.then(async () => {
      // Edited on another computer while its delete could still be undone: it stays.
      for (const id of pending?.ids.filter((id) => rows.includes(id)) ?? []) {
        gone.delete(id);
        pending!.ids = pending!.ids.filter((x) => x !== id);
      }
      if (pending && !pending.ids.length && !pending.lost.length) {
        clearTimeout(pending.timer);
        pending = null;
        undoBar.hidden = true;
      }
      const d = draft;
      if (!d) return void refresh();
      const to = moved.find(([from]) => from === d.id)?.[1];
      if (to === undefined && (d.id === null || !rows.includes(d.id))) return;
      const all = await api.list().catch(() => null);
      if (!all || draft !== d) return;
      const p = all.find((x) => x.id === (to ?? d.id));
      if (to !== undefined && p) {
        // What was saved here is now in that copy: typing goes on there.
        d.id = to;
        d.updatedAt = p.updatedAt;
      }
      if (d.dirty) return;
      if (!p) {
        // Deleted on another computer.
        draft = null;
        showView(false);
        return void refresh();
      }
      const { selectionStart, selectionEnd, scrollTop } = bodyEl;
      Object.assign(d, { ...p, dirty: false });
      written = { name: p.name, body: p.body };
      nameEl.value = p.name;
      if (bodyEl.value !== p.body) {
        bodyEl.value = p.body;
        bodyEl.setSelectionRange(selectionStart, selectionEnd);
        bodyEl.scrollTop = scrollTop;
      }
      renderTags();
      renderPin();
    });
  });
  // The filters are measured to fold them, which needs the tab to be showing.
  new MutationObserver(() => {
    if (!el.hidden && !draft) render();
  }).observe(el, { attributes: true, attributeFilter: ["hidden"] });

  void refresh();
}
