/// <reference types="vite/client" />
// Sign PDF window (sign.html, label "sign"), opened by src-tauri/src/sign.rs from the main
// window's Sign PDF button. Open or drop a PDF; pdf.js shows every page. Click a saved item
// (items.ts), then click a page to place it (or drag it onto the page); drag it to move, the corner
// to resize, the handle above to turn it (R: a quarter turn), × or Delete to remove. Save draws the items into a copy with pdf-lib (stamp.ts) and sign_save writes it
// next to the original as "<name> (signed).pdf".
import "./polyfill"; // first: pdf.js needs it on older WebKit (macOS 10.15, 11)
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import * as pdfjs from "pdfjs-dist/legacy/build/pdf.mjs";
import type { PDFDocumentProxy, PDFPageProxy, RenderTask } from "pdfjs-dist/legacy/build/pdf.mjs";
import PdfWorker from "./pdf-worker?worker";
import "../styles.css";
import "./sign.css";
import { fillIcons, icon } from "../icons";
import { ask, mountItems, toBytes, type Ready } from "./items";
import { EncryptedError, stampPdf, type Placement } from "./stamp";

// One worker for every PDF opened in this window (pdf-worker.ts loads the polyfills first).
pdfjs.GlobalWorkerOptions.workerPort = new PdfWorker();
/** Most pixels a page canvas gets (as the pdf.js viewer): a huge page at high zoom stays sharp enough, not blank. */
const MAX_CANVAS_PIXELS = 16_777_216;

type PageView = {
  proxy: PDFPageProxy;
  box: HTMLDivElement;
  canvas: HTMLCanvasElement;
  layer: HTMLDivElement;
  /** Size as shown at zoom 1, in points (rotation applied). */
  w: number;
  h: number;
  renderedZoom: number;
  task: RenderTask | null;
};

const isMac = navigator.userAgent.includes("Mac");
const mod = isMac ? "⌘" : "Ctrl+";
const pagesEl = document.getElementById("pages")!;
const emptyEl = document.getElementById("empty") as HTMLButtonElement;
const nameEl = document.getElementById("name")!;
const hintEl = document.getElementById("hint")!;
const saveBtn = document.getElementById("save") as HTMLButtonElement;
const undoBtn = document.getElementById("undo") as HTMLButtonElement;
const redoBtn = document.getElementById("redo") as HTMLButtonElement;
const zoomIn = document.getElementById("zoom-in") as HTMLButtonElement;
const zoomOut = document.getElementById("zoom-out") as HTMLButtonElement;
const zoomFit = document.getElementById("zoom-fit") as HTMLButtonElement;
const zoomLabel = document.getElementById("zoom-label") as HTMLInputElement;
const doneEl = document.getElementById("done")!;
const doneName = document.getElementById("done-name")!;
const errorEl = document.getElementById("error")!;
const redoKey = isMac ? "⇧⌘Z" : "Ctrl+Y";
document.getElementById("keys")!.textContent = `Del removes · R rotates · ${mod}Z undo · ${redoKey} redo · Esc cancels`;
saveBtn.title = `Save a signed copy (${mod}S)`;
undoBtn.title = `Undo (${mod}Z)`;
redoBtn.title = `Redo (${redoKey})`;
document.getElementById("open")!.title = `Open a PDF (${mod}O)`;
fillIcons();

const log = (message: string) => void invoke("app_log", { level: "error", message: `sign: ${message}` }).catch(() => {});

let pdf: PDFDocumentProxy | null = null;
let docId = -1;
let original: Uint8Array | null = null;
let fileName = "";
let pages: PageView[] = [];
let zoom = 1;
/** True while the zoom is Fit: resizing the window fits the page again. */
let fitted = true;
let placements: Placement[] = [];
const history: Placement[][] = [];
const future: Placement[][] = []; // what Undo took back, for Redo
let selected: number | null = null;
let armed: Ready | null = null;
let nextId = 1;
let dirty = false;
let savedPath = "";
let opening = 0; // bumps per open, so a slow earlier open never wins

const items = mountItems(
  document.getElementById("items")!,
  (ready) => {
    armed = ready;
    showHint();
  },
  // A saved item dragged out of the panel and let go over a page lands there.
  (x, y) => {
    const layer = document.elementFromPoint(x, y)?.closest<HTMLElement>(".sg-layer");
    if (!layer || !armed) return;
    const r = layer.getBoundingClientRect();
    place(Number(layer.dataset.page), (x - r.left) / r.width, (y - r.top) / r.height);
  },
);

function showError(text: string): void {
  errorEl.textContent = text;
  errorEl.hidden = !text;
}

function showHint(): void {
  document.body.classList.toggle("sg-armed", !!armed && !!pdf);
  if (armed && !pdf) hintEl.textContent = "Open a PDF first, then click the page to place it.";
  else if (armed) hintEl.textContent = `Click on the page to place “${armed.label}” · Esc to cancel`;
  hintEl.hidden = !armed;
}

function disarm(): void {
  armed = null;
  items.setArmed(null);
  showHint();
}

function updateButtons(): void {
  saveBtn.disabled = !pdf || placements.length === 0;
  undoBtn.disabled = history.length === 0;
  redoBtn.disabled = future.length === 0;
  for (const b of [zoomIn, zoomOut, zoomFit, zoomLabel]) b.disabled = !pdf;
  if (document.activeElement !== zoomLabel) zoomLabel.value = `${Math.round(zoom * 100)}%`;
}

// ---------- opening ----------

async function confirmDiscard(): Promise<boolean> {
  if (!dirty) return true;
  return ask("Unsaved signatures", "The items you placed are not saved yet. Leave without saving?", "Leave without saving", "Keep editing");
}

async function choosePdf(): Promise<void> {
  const picked = await open({ multiple: false, filters: [{ name: "PDF", extensions: ["pdf"] }] });
  if (picked && !Array.isArray(picked)) await openPdf(picked);
}

async function openPdf(path: string): Promise<void> {
  if (!(await confirmDiscard())) return;
  const mine = ++opening;
  showError("");
  try {
    const id = await invoke<number>("sign_load", { path });
    const bytes = toBytes(await invoke<unknown>("sign_read", { id }));
    const task = pdfjs.getDocument({
      data: bytes.slice(), // pdf.js takes over the buffer it is given; keep ours for saving
      cMapUrl: "/pdfjs/cmaps/",
      cMapPacked: true,
      standardFontDataUrl: "/pdfjs/standard_fonts/",
      wasmUrl: "/pdfjs/wasm/",
      iccUrl: "/pdfjs/iccs/",
    });
    task.onPassword = () => {
      void task.destroy();
    };
    let doc: PDFDocumentProxy;
    try {
      doc = await task.promise;
    } catch (e) {
      if (mine !== opening) return;
      if (String(e).includes("Password") || String(e).includes("password")) {
        showError("This PDF has a password. Open it in another app, save it without the password, then try again.");
      } else {
        log(`open ${path}: ${e}`);
        showError("This file could not be opened as a PDF.");
      }
      return;
    }
    if (mine !== opening) return void doc.loadingTask.destroy();
    await pdf?.loadingTask.destroy();
    pdf = doc;
    docId = id;
    original = bytes;
    fileName = path.split(/[\\/]/).pop() ?? path;
    placements = [];
    history.length = 0;
    future.length = 0;
    selected = null;
    dirty = false;
    savedPath = "";
    doneEl.hidden = true;
    nameEl.textContent = `${fileName} · ${doc.numPages} ${doc.numPages === 1 ? "page" : "pages"}`;
    nameEl.classList.add("open");
    nameEl.title = path;
    if (!(await buildPages(doc, mine))) return;
    showHint();
    updateButtons();
  } catch (e) {
    if (mine !== opening) return; // a newer open closed this one on purpose
    log(`open ${path}: ${e}`);
    showError(`Could not open the PDF: ${e}`);
  }
}

// ---------- pages ----------

const observer = new IntersectionObserver(
  (entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      const view = pages.find((p) => p.box === entry.target);
      if (view) renderPage(view);
    }
  },
  { root: pagesEl, rootMargin: "800px 0px" },
);

/** Builds the page boxes; false when a newer open (`opening` moved on) took over meanwhile. */
async function buildPages(doc: PDFDocumentProxy, mine: number): Promise<boolean> {
  observer.disconnect();
  for (const p of pages) p.task?.cancel();
  pages = [];
  pagesEl.replaceChildren();
  for (let i = 1; i <= doc.numPages; i++) {
    const proxy = await doc.getPage(i);
    if (mine !== opening) return false;
    const vp = proxy.getViewport({ scale: 1 });
    const box = document.createElement("div");
    box.className = "sg-sheet-page";
    const canvas = document.createElement("canvas");
    const layer = document.createElement("div");
    layer.className = "sg-layer";
    layer.dataset.page = String(i - 1);
    const no = document.createElement("span");
    no.className = "sg-page-no";
    no.textContent = `Page ${i}`;
    box.append(canvas, layer, no);
    pagesEl.append(box);
    pages.push({ proxy, box, canvas, layer, w: vp.width, h: vp.height, renderedZoom: 0, task: null });
  }
  fitZoom();
  pagesEl.scrollTop = 0;
  for (const p of pages) observer.observe(p.box);
  return true;
}

function layout(): void {
  for (const p of pages) {
    p.box.style.width = `${Math.round(p.w * zoom)}px`;
    p.box.style.height = `${Math.round(p.h * zoom)}px`;
  }
  // Pages near the view render again at the new size (the others when scrolled to).
  const view = pagesEl.getBoundingClientRect();
  for (const p of pages) {
    const r = p.box.getBoundingClientRect();
    if (r.bottom > view.top - 800 && r.top < view.bottom + 800) renderPage(p);
  }
  updateButtons();
}

function setZoom(next: number, fit = false): void {
  fitted = fit;
  const old = zoom;
  zoom = Math.min(4, Math.max(0.25, next));
  // Keep the middle of the view where it was.
  const mid = (pagesEl.scrollTop + pagesEl.clientHeight / 2) / Math.max(1, pagesEl.scrollHeight);
  layout();
  if (old !== zoom) pagesEl.scrollTop = mid * pagesEl.scrollHeight - pagesEl.clientHeight / 2;
}

function fitZoom(): void {
  const widest = Math.max(1, ...pages.map((p) => p.w));
  // Room: the padding both sides and a vertical scroll bar.
  setZoom(Math.min(1.6, (pagesEl.clientWidth - 64) / widest), true);
}

function renderPage(p: PageView): void {
  if (p.renderedZoom === zoom) return;
  p.task?.cancel();
  const dpr = Math.max(1, window.devicePixelRatio || 1);
  const scale = Math.min(zoom * dpr, Math.sqrt(MAX_CANVAS_PIXELS / (p.w * p.h)));
  const viewport = p.proxy.getViewport({ scale });
  const canvas = document.createElement("canvas");
  canvas.width = Math.floor(viewport.width);
  canvas.height = Math.floor(viewport.height);
  const at = zoom;
  const task = p.proxy.render({ canvas, canvasContext: canvas.getContext("2d")!, viewport });
  p.task = task;
  p.renderedZoom = at;
  task.promise
    .then(() => {
      // Swap in the finished picture, so the old one stays until the new one is ready.
      p.canvas.replaceWith(canvas);
      p.canvas = canvas;
    })
    .catch((e: unknown) => {
      if (String(e).includes("Rendering cancelled")) return;
      p.renderedZoom = 0;
      log(`render page: ${e}`);
    });
}

// ---------- placed items ----------

function snapshot(): void {
  history.push(placements.map((p) => ({ ...p })));
  if (history.length > 100) history.shift();
  future.length = 0;
}

function changed(): void {
  // Nothing placed (all removed or undone) is nothing to lose.
  dirty = placements.length > 0;
  doneEl.hidden = true;
  drawStamps();
  updateButtons();
}

function undo(): void {
  const prev = history.pop();
  if (!prev) return;
  future.push(placements);
  placements = prev;
  if (selected !== null && !placements.some((p) => p.id === selected)) selected = null;
  changed();
}

function redo(): void {
  const next = future.pop();
  if (!next) return;
  history.push(placements);
  placements = next;
  if (selected !== null && !placements.some((p) => p.id === selected)) selected = null;
  changed();
}

/** Half the width and height of the item's turned outline, as fractions of its page. */
function halfOutline(p: Placement): { hx: number; hy: number } {
  const view = pages[p.page];
  const a = ((p.angle ?? 0) * Math.PI) / 180;
  const c = Math.abs(Math.cos(a));
  const s = Math.abs(Math.sin(a));
  const w = p.fw * view.w;
  const h = p.fh * view.h;
  return { hx: (w * c + h * s) / 2 / view.w, hy: (w * s + h * c) / 2 / view.h };
}

/** Slides the item so its turned outline stays on the page (centred if it is bigger than the page). */
function keepOnPage(p: Placement): void {
  const { hx, hy } = halfOutline(p);
  const cx = clamp(p.fx + p.fw / 2, Math.min(hx, 0.5), Math.max(1 - hx, 0.5));
  const cy = clamp(p.fy + p.fh / 2, Math.min(hy, 0.5), Math.max(1 - hy, 0.5));
  p.fx = cx - p.fw / 2;
  p.fy = cy - p.fh / 2;
}

/** Whether the item's turned outline is on the page. */
function onPage(p: Placement): boolean {
  const { hx, hy } = halfOutline(p);
  const cx = p.fx + p.fw / 2;
  const cy = p.fy + p.fh / 2;
  const e = 1e-9;
  return cx - hx >= -e && cx + hx <= 1 + e && cy - hy >= -e && cy + hy <= 1 + e;
}

function position(el: HTMLElement, p: Placement): void {
  el.style.left = `${p.fx * 100}%`;
  el.style.top = `${p.fy * 100}%`;
  el.style.width = `${p.fw * 100}%`;
  el.style.height = `${p.fh * 100}%`;
  el.style.transform = p.angle ? `rotate(${p.angle}deg)` : "";
}

/** A quarter turn clockwise for the selected item. */
function turnSelected(): void {
  const p = placements.find((q) => q.id === selected);
  if (!p) return;
  snapshot();
  p.angle = ((p.angle ?? 0) + 90) % 360;
  keepOnPage(p);
  changed();
}

function remove(id: number): void {
  snapshot();
  placements = placements.filter((p) => p.id !== id);
  if (selected === id) selected = null;
  changed();
}

function drawStamps(): void {
  for (const page of pages) {
    const index = Number(page.layer.dataset.page);
    const els = placements
      .filter((p) => p.page === index)
      .map((p) => {
        const el = document.createElement("div");
        el.className = "sg-stamp";
        el.dataset.id = String(p.id);
        position(el, p);
        const img = document.createElement("img");
        img.src = p.png;
        img.alt = "";
        img.draggable = false;
        el.append(img);
        if (p.id === selected) {
          el.classList.add("on");
          const del = document.createElement("button");
          del.type = "button";
          del.className = "sg-stamp-del";
          del.textContent = "×";
          del.title = "Remove (Delete)";
          del.setAttribute("aria-label", "Remove");
          const size = document.createElement("span");
          size.className = "sg-stamp-size";
          size.title = "Drag to resize";
          const turn = document.createElement("span");
          turn.className = "sg-stamp-rot";
          turn.title = "Drag to rotate (R turns it a quarter)";
          turn.innerHTML = icon("rotate", 12);
          el.append(del, size, turn);
        }
        return el;
      });
    page.layer.replaceChildren(...els);
  }
}

/** Places the ready item centred on the click, inside the page. */
function place(page: number, fx: number, fy: number): void {
  if (!armed) return;
  const view = pages[page];
  let fw = armed.w / view.w;
  let fh = armed.h / view.h;
  // Never bigger than the page.
  const shrink = Math.min(1, 0.9 / fw, 0.9 / fh);
  fw *= shrink;
  fh *= shrink;
  const p: Placement = {
    id: nextId++,
    page,
    fx: clamp(fx - fw / 2, 0, 1 - fw),
    fy: clamp(fy - fh / 2, 0, 1 - fh),
    fw,
    fh,
    png: armed.png,
  };
  snapshot();
  placements.push(p);
  selected = p.id;
  disarm();
  changed();
}

const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

type Drag = { mode: "move" | "size" | "turn"; id: number; layer: HTMLElement; x: number; y: number; start: Placement; moved: boolean };
let drag: Drag | null = null;

pagesEl.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  const target = e.target as HTMLElement;
  const layer = target.closest<HTMLElement>(".sg-layer");
  if (!layer) return;
  const page = Number(layer.dataset.page);
  const stampEl = target.closest<HTMLElement>(".sg-stamp");
  if (target.closest(".sg-stamp-del") && stampEl) {
    e.preventDefault();
    remove(Number(stampEl.dataset.id));
    return;
  }
  const r = layer.getBoundingClientRect();
  if (stampEl && !armed) {
    const id = Number(stampEl.dataset.id);
    const p = placements.find((q) => q.id === id)!;
    selected = id;
    const mode = target.closest(".sg-stamp-rot") ? "turn" : target.closest(".sg-stamp-size") ? "size" : "move";
    drag = { mode, id, layer, x: e.clientX, y: e.clientY, start: { ...p }, moved: false };
    layer.setPointerCapture(e.pointerId);
    document.body.classList.toggle("sg-turning", mode === "turn");
    drawStamps();
    return;
  }
  if (armed) {
    place(page, (e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height);
    return;
  }
  if (selected !== null) {
    selected = null;
    drawStamps();
  }
});

pagesEl.addEventListener("pointermove", (e) => {
  if (!drag || !(e.buttons & 1)) return;
  const r = drag.layer.getBoundingClientRect();
  const dx = (e.clientX - drag.x) / r.width;
  const dy = (e.clientY - drag.y) / r.height;
  if (!drag.moved && Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 3) return;
  const p = placements.find((q) => q.id === drag!.id);
  if (!p) return;
  if (!drag.moved) {
    // The state before this drag goes on the undo list once, when it really starts.
    history.push(placements.map((q) => (q.id === drag!.id ? { ...drag!.start } : { ...q })));
    future.length = 0;
    drag.moved = true;
  }
  const s = drag.start;
  const a = ((s.angle ?? 0) * Math.PI) / 180;
  const cos = Math.cos(a);
  const sin = Math.sin(a);
  if (drag.mode === "move") {
    p.fx = s.fx + dx;
    p.fy = s.fy + dy;
    keepOnPage(p);
  } else if (drag.mode === "turn") {
    // The handle points from the centre to the pointer; it snaps straight near each quarter.
    const cx = r.left + (s.fx + s.fw / 2) * r.width;
    const cy = r.top + (s.fy + s.fh / 2) * r.height;
    let deg = (Math.atan2(e.clientX - cx, cy - e.clientY) * 180) / Math.PI;
    deg = ((deg % 360) + 360) % 360;
    for (const q of [0, 90, 180, 270, 360]) if (Math.abs(deg - q) < 5) deg = q % 360;
    p.angle = Math.round(deg) % 360;
    keepOnPage(p);
  } else {
    // Keep the shape: the width follows the pointer along the item's own edge, the height keeps the
    // ratio, and the (turned) top-left corner stays where it is.
    const W = r.width;
    const H = r.height;
    const w0 = s.fw * W;
    const h0 = s.fh * H;
    const ratio = h0 / w0;
    const tlx = s.fx * W + w0 / 2 - (w0 / 2) * cos + (h0 / 2) * sin;
    const tly = s.fy * H + h0 / 2 - (w0 / 2) * sin - (h0 / 2) * cos;
    const apply = (w: number) => {
      const h = w * ratio;
      const cx = tlx + (w / 2) * cos - (h / 2) * sin;
      const cy = tly + (w / 2) * sin + (h / 2) * cos;
      p.fw = w / W;
      p.fh = h / H;
      p.fx = (cx - w / 2) / W;
      p.fy = (cy - h / 2) / H;
    };
    const along = (e.clientX - drag.x) * cos + (e.clientY - drag.y) * sin;
    const want = Math.max(12, w0 + along);
    apply(want);
    if (!onPage(p)) {
      // As big as still fits on the page.
      let lo = 12;
      let hi = want;
      for (let i = 0; i < 24; i++) {
        const mid = (lo + hi) / 2;
        apply(mid);
        if (onPage(p)) lo = mid;
        else hi = mid;
      }
      apply(lo);
    }
  }
  const el = drag.layer.querySelector<HTMLElement>(`.sg-stamp[data-id="${p.id}"]`);
  if (el) position(el, p);
});

pagesEl.addEventListener("pointerup", () => {
  if (drag?.moved) changed();
  drag = null;
  document.body.classList.remove("sg-turning");
});

// ---------- save, copy, show, drag ----------

async function save(): Promise<void> {
  if (!pdf || !original || placements.length === 0) return;
  saveBtn.disabled = true;
  showError("");
  // This PDF and its items as they are now: another PDF opened while stamping must not mix in.
  const id = docId;
  const source = original;
  const items = placements.map((p) => ({ ...p }));
  try {
    const bytes = await stampPdf(source, items);
    if (id !== docId) return;
    savedPath = await invoke<string>("sign_save", bytes, { headers: { "x-doc": String(id) } });
    dirty = false;
    doneName.textContent = savedPath.split(/[\\/]/).pop() ?? savedPath;
    doneEl.hidden = false;
  } catch (e) {
    if (e instanceof EncryptedError) {
      showError("This PDF is protected, so a signed copy cannot be made. Save it without protection in another app, then try again.");
    } else {
      log(`save: ${e}`);
      showError(`Could not save: ${e}`);
    }
  } finally {
    updateButtons();
  }
}

document.getElementById("done-copy")!.addEventListener("click", (e) => {
  const b = e.currentTarget as HTMLButtonElement;
  invoke("compress_copy", { path: savedPath })
    .then(() => {
      b.textContent = "Copied";
      setTimeout(() => (b.textContent = "Copy"), 1500);
    })
    .catch((err) => log(`copy: ${err}`));
});
document.getElementById("done-show")!.addEventListener("click", () => {
  invoke("compress_reveal", { path: savedPath }).catch((e) => log(`show: ${e}`));
});

/** A small indigo square for the drag preview. */
function dragIcon(): string {
  const c = document.createElement("canvas");
  c.width = c.height = 32;
  const g = c.getContext("2d")!;
  g.fillStyle = "#2F4CC8";
  g.fillRect(0, 0, 32, 32);
  return c.toDataURL("image/png");
}
const dragEl = document.getElementById("done-drag")!;
let dragFrom: { x: number; y: number } | null = null;
dragEl.addEventListener("pointerdown", (e) => {
  if (e.button === 0) dragFrom = { x: e.clientX, y: e.clientY };
});
dragEl.addEventListener("pointermove", (e) => {
  if (!dragFrom || !(e.buttons & 1) || Math.hypot(e.clientX - dragFrom.x, e.clientY - dragFrom.y) < 4) return;
  dragFrom = null;
  void startDrag({ item: [savedPath], icon: dragIcon() });
});
dragEl.addEventListener("pointerup", () => (dragFrom = null));

// ---------- buttons, keys, drop, close ----------

document.getElementById("open")!.addEventListener("click", () => void choosePdf());
emptyEl.addEventListener("click", () => void choosePdf());
saveBtn.addEventListener("click", () => void save());
undoBtn.addEventListener("click", undo);
redoBtn.addEventListener("click", redo);
zoomIn.addEventListener("click", () => setZoom(zoom * 1.2));
zoomOut.addEventListener("click", () => setZoom(zoom / 1.2));
zoomFit.addEventListener("click", fitZoom);
// The zoom box: type a percent (25 to 400), then Enter or click away; Esc puts it back.
zoomLabel.addEventListener("focus", () => zoomLabel.select());
zoomLabel.addEventListener("keydown", (e) => {
  if (e.key === "Enter") zoomLabel.blur();
  else if (e.key === "Escape") {
    e.stopPropagation();
    zoomLabel.value = "";
    zoomLabel.blur();
  }
});
zoomLabel.addEventListener("blur", () => {
  const typed = Number.parseFloat(zoomLabel.value);
  zoomLabel.value = "";
  if (Number.isFinite(typed) && typed > 0) setZoom(typed / 100);
  updateButtons();
});

document.addEventListener("keydown", (e) => {
  const cmd = isMac ? e.metaKey : e.ctrlKey;
  const typing = e.target instanceof Element && e.target.closest("input, textarea, select");
  const key = e.key.toLowerCase();
  if (cmd && key === "o") {
    e.preventDefault();
    void choosePdf();
  } else if (cmd && key === "s") {
    e.preventDefault();
    void save();
  } else if (typing) {
    return;
  } else if ((cmd && key === "y") || (cmd && e.shiftKey && key === "z")) {
    e.preventDefault();
    redo();
  } else if (cmd && key === "z") {
    e.preventDefault();
    undo();
  } else if ((e.key === "Delete" || e.key === "Backspace") && selected !== null) {
    e.preventDefault();
    remove(selected);
  } else if (key === "r" && !cmd && !e.altKey && selected !== null) {
    e.preventDefault();
    turnSelected();
  } else if (e.key === "Escape") {
    if (armed) disarm();
    else if (selected !== null) {
      selected = null;
      drawStamps();
    }
  }
});

let resizeTimer = 0;
window.addEventListener("resize", () => {
  clearTimeout(resizeTimer);
  // Still on Fit: fit the new width (the page was cut off when the window got smaller).
  resizeTimer = window.setTimeout(() => pdf && (fitted ? fitZoom() : layout()), 150);
});

void getCurrentWebview().onDragDropEvent((e) => {
  const t = e.payload.type;
  pagesEl.classList.toggle("over", t === "enter" || t === "over");
  if (t === "drop") {
    const file = e.payload.paths.find((p) => p.toLowerCase().endsWith(".pdf"));
    if (file) void openPdf(file);
    else showError("Drop a PDF file.");
  }
});

// Closing with placed items not saved asks first.
const win = getCurrentWindow();
void win.onCloseRequested(async (e) => {
  if (!dirty) return;
  e.preventDefault();
  if (await confirmDiscard()) {
    dirty = false;
    await win.destroy();
  }
});

updateButtons();
