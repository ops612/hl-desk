// Sign PDF: the Saved panel (Today's date, then signatures, chops and text kept in sign.db) and
// the sheets that add them. Clicking an item gets it ready to place: main.ts is told with the
// picture to draw (text and the date are drawn as a picture at that moment) and its start size.
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { DATE_FORMATS, clearWhite, contentBox, formatDate, startSize, type DateFormat } from "./pixels";

type Kind = "signature" | "picture" | "text";
type Item = { id: number; kind: Kind; label: string; text: string; image: string; createdAt: number };
/** Something ready to place: the picture and its start size on the page in points. */
export type Ready = { label: string; png: string; w: number; h: number };

/** Pixels per point for text drawn as a picture (288 dpi: sharp when printed). */
const TEXT_SCALE = 4;
const TEXT_PT = 11;
const DATE_KEY = "hl-sign-date-format";
const PICTURE_TYPES = ["png", "jpg", "jpeg", "webp", "bmp", "gif"];

const log = (message: string) => void invoke("app_log", { level: "error", message: `sign: ${message}` }).catch(() => {});

// ---------- pictures ----------

/** Text drawn in ink as a PNG, `TEXT_PT` points high per line, see-through behind. */
export async function textPicture(text: string): Promise<{ png: string; w: number; h: number }> {
  const px = TEXT_PT * TEXT_SCALE;
  const family = `"IBM Plex Sans", "Microsoft JhengHei", "PingFang HK", "Noto Sans CJK TC", sans-serif`;
  const font = `400 ${px}px ${family}`;
  await document.fonts.load(font).catch(() => {});
  const lines = text.replace(/\r/g, "").split("\n");
  const c = document.createElement("canvas");
  let g = c.getContext("2d")!;
  g.font = font;
  const lineHeight = Math.round(px * 1.35);
  const pad = 2 * TEXT_SCALE;
  c.width = Math.ceil(Math.max(1, ...lines.map((l) => g.measureText(l).width))) + pad * 2;
  c.height = lineHeight * lines.length + pad * 2;
  g = c.getContext("2d")!;
  g.font = font;
  g.fillStyle = "#0B1220";
  g.textBaseline = "middle";
  lines.forEach((line, i) => g.fillText(line, pad, pad + i * lineHeight + lineHeight / 2));
  return { png: c.toDataURL("image/png"), w: c.width / TEXT_SCALE, h: c.height / TEXT_SCALE };
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("This picture could not be read."));
    img.src = src;
  });
}

/**
 * A picture scaled so its longest side is at most `max` pixels, white paper made see-through when
 * asked, and trimmed to what is drawn. Null when nothing is left.
 */
function cleanPicture(img: HTMLImageElement | HTMLCanvasElement, max: number, removeWhite: boolean): string | null {
  const w0 = img instanceof HTMLImageElement ? img.naturalWidth : img.width;
  const h0 = img instanceof HTMLImageElement ? img.naturalHeight : img.height;
  const scale = Math.min(1, max / Math.max(w0, h0, 1));
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(w0 * scale));
  c.height = Math.max(1, Math.round(h0 * scale));
  const g = c.getContext("2d", { willReadFrequently: true })!;
  g.drawImage(img, 0, 0, c.width, c.height);
  const data = g.getImageData(0, 0, c.width, c.height);
  if (removeWhite) {
    clearWhite(data.data);
    g.putImageData(data, 0, 0);
  }
  const box = contentBox(data.data, c.width, c.height);
  if (!box) return null;
  const pad = 4;
  const x = Math.max(0, box.x - pad);
  const y = Math.max(0, box.y - pad);
  const out = document.createElement("canvas");
  out.width = Math.min(c.width - x, box.w + pad * 2);
  out.height = Math.min(c.height - y, box.h + pad * 2);
  out.getContext("2d")!.drawImage(c, x, y, out.width, out.height, 0, 0, out.width, out.height);
  return out.toDataURL("image/png");
}

/** Bytes from a Rust Response (ArrayBuffer on the fast path, a number array on the fallback). */
export function toBytes(data: unknown): Uint8Array {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength));
  if (Array.isArray(data)) return Uint8Array.from(data as number[]);
  throw new Error("unexpected file data");
}

async function readFile(path: string): Promise<Uint8Array> {
  const id = await invoke<number>("sign_load", { path });
  return toBytes(await invoke<unknown>("sign_read", { id }));
}

// ---------- sheets ----------

/**
 * A modal sheet; returns its box and a close function. Esc closes it; a press outside closes it
 * only when `outsideCloses` (a question), so a stroke or click that strays off a signature or text
 * sheet never throws away what was drawn or typed.
 */
export function openSheet(title: string, outsideCloses = false): { sheet: HTMLElement; close: () => void } {
  const back = document.createElement("div");
  back.className = "sg-sheet-back";
  const sheet = document.createElement("div");
  sheet.className = "sg-sheet";
  sheet.setAttribute("role", "dialog");
  sheet.setAttribute("aria-modal", "true");
  const h = document.createElement("h2");
  h.textContent = title;
  sheet.append(h);
  back.append(sheet);
  document.body.append(back);
  const close = () => {
    back.remove();
    document.removeEventListener("keydown", onKey, true);
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
    }
  };
  document.addEventListener("keydown", onKey, true);
  if (outsideCloses) {
    back.addEventListener("pointerdown", (e) => {
      if (e.target === back) close();
    });
  }
  return { sheet, close };
}

/** A Yes/No question in a sheet. */
export function ask(title: string, text: string, yes: string, no = "Cancel"): Promise<boolean> {
  return new Promise((resolve) => {
    const { sheet, close } = openSheet(title, true);
    const p = document.createElement("p");
    p.textContent = text;
    const row = document.createElement("div");
    row.className = "sg-sheet-buttons";
    const noBtn = button("btn", no);
    const yesBtn = button("btn-primary", yes);
    row.append(noBtn, yesBtn);
    sheet.append(p, row);
    let answered = false;
    const answer = (v: boolean) => {
      answered = true;
      close();
      resolve(v);
    };
    noBtn.addEventListener("click", () => answer(false));
    yesBtn.addEventListener("click", () => answer(true));
    // Esc or a click outside: no.
    new MutationObserver((_, obs) => {
      if (!sheet.isConnected) {
        obs.disconnect();
        if (!answered) resolve(false);
      }
    }).observe(document.body, { childList: true });
    yesBtn.focus();
  });
}

function button(cls: string, text: string): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = cls;
  b.textContent = text;
  return b;
}

function labelField(text: string, value: string, placeholder = ""): { label: HTMLLabelElement; input: HTMLInputElement } {
  const label = document.createElement("label");
  label.textContent = text;
  const input = document.createElement("input");
  input.className = "field";
  input.value = value;
  input.placeholder = placeholder;
  input.maxLength = 60;
  label.append(input);
  return { label, input };
}

function sheetButtons(sheet: HTMLElement, saveText = "Save"): { save: HTMLButtonElement; cancel: HTMLButtonElement; error: HTMLElement } {
  const error = document.createElement("p");
  error.className = "sg-sheet-error";
  error.setAttribute("role", "alert");
  error.hidden = true;
  const row = document.createElement("div");
  row.className = "sg-sheet-buttons";
  const cancel = button("btn", "Cancel");
  const save = button("btn-primary", saveText);
  row.append(cancel, save);
  sheet.append(error, row);
  return { save, cancel, error };
}

async function addItem(kind: Kind, label: string, text: string, image: string): Promise<void> {
  await invoke("sign_item_add", { kind, label, text, image });
}

/** Draw a signature with the mouse, trackpad or pen. */
function signatureSheet(done: () => void): void {
  const { sheet, close } = openSheet("New signature");
  const name = labelField("Name", "", "Signature");
  const pad = document.createElement("canvas");
  pad.className = "sg-pad";
  const row = document.createElement("div");
  row.className = "sg-pad-row";
  row.innerHTML = `<span class="hint">Sign in the box</span>`;
  const colors = [
    ["#0B1220", "Black"],
    ["#1F3A93", "Blue"],
    ["#B3261E", "Red"],
  ];
  let color = colors[0][0];
  const swatches = colors.map(([c, title]) => {
    const s = button("sg-swatch", "");
    s.style.setProperty("--c", c);
    s.title = title;
    s.setAttribute("role", "radio");
    s.setAttribute("aria-label", title);
    s.setAttribute("aria-checked", String(c === color));
    s.addEventListener("click", () => {
      color = c;
      swatches.forEach((o) => o.setAttribute("aria-checked", String(o === s)));
      redraw();
    });
    return s;
  });
  const clear = button("btn sg-small", "Clear");
  row.append(...swatches, clear);
  sheet.append(name.label, pad, row);
  const { save, cancel, error } = sheetButtons(sheet);
  save.disabled = true;

  // Strokes in CSS pixels; redrawn on a colour change.
  const strokes: [number, number][][] = [];
  const dpr = Math.max(1, window.devicePixelRatio || 1);
  const g = pad.getContext("2d")!;
  const size = () => {
    pad.width = Math.round(pad.clientWidth * dpr * 2);
    pad.height = Math.round(pad.clientHeight * dpr * 2);
    redraw();
  };
  function redraw(): void {
    const k = pad.width / Math.max(1, pad.clientWidth);
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, pad.width, pad.height);
    g.setTransform(k, 0, 0, k, 0, 0);
    g.lineCap = "round";
    g.lineJoin = "round";
    g.lineWidth = 2.4;
    g.strokeStyle = color;
    for (const s of strokes) {
      g.beginPath();
      g.moveTo(s[0][0], s[0][1]);
      if (s.length === 1) g.lineTo(s[0][0] + 0.1, s[0][1]);
      // Through the midpoints, so the line is smooth rather than jagged.
      for (let i = 1; i < s.length - 1; i++) {
        const mx = (s[i][0] + s[i + 1][0]) / 2;
        const my = (s[i][1] + s[i + 1][1]) / 2;
        g.quadraticCurveTo(s[i][0], s[i][1], mx, my);
      }
      if (s.length > 1) g.lineTo(s[s.length - 1][0], s[s.length - 1][1]);
      g.stroke();
    }
    save.disabled = strokes.length === 0;
  }
  requestAnimationFrame(size);
  const at = (e: PointerEvent): [number, number] => {
    const r = pad.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  };
  let drawing = false;
  pad.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    pad.setPointerCapture(e.pointerId);
    drawing = true;
    strokes.push([at(e)]);
    redraw();
  });
  pad.addEventListener("pointermove", (e) => {
    if (!drawing) return;
    strokes[strokes.length - 1].push(at(e));
    redraw();
  });
  pad.addEventListener("pointerup", () => (drawing = false));
  clear.addEventListener("click", () => {
    strokes.length = 0;
    redraw();
  });
  cancel.addEventListener("click", close);
  save.addEventListener("click", async () => {
    const png = cleanPicture(pad, 1200, false);
    if (!png) return;
    save.disabled = true;
    try {
      await addItem("signature", name.input.value.trim() || "Signature", "", png);
      close();
      done();
    } catch (e) {
      error.textContent = String(e);
      error.hidden = false;
      save.disabled = false;
    }
  });
}

/** A chop, stamp or signature from a picture file; white paper made see-through. */
async function pictureSheet(done: () => void): Promise<void> {
  const picked = await open({ multiple: false, filters: [{ name: "Pictures", extensions: PICTURE_TYPES }] });
  if (!picked || Array.isArray(picked)) return;
  const { sheet, close } = openSheet("New chop or picture");
  const name = labelField("Name", "", "Company chop");
  const preview = document.createElement("div");
  preview.className = "sg-preview";
  preview.innerHTML = `<span class="hint">Loading…</span>`;
  const check = document.createElement("label");
  check.className = "sg-check";
  check.innerHTML = `<input type="checkbox" checked /> Remove the white background`;
  const removeWhite = check.querySelector("input")!;
  sheet.append(name.label, preview, check);
  const { save, cancel, error } = sheetButtons(sheet);
  save.disabled = true;
  cancel.addEventListener("click", close);

  let png: string | null = null;
  let img: HTMLImageElement;
  try {
    const bytes = await readFile(picked);
    const ext = picked.split(".").pop()?.toLowerCase() ?? "png";
    const type = ext === "jpg" ? "image/jpeg" : `image/${ext}`;
    img = await loadImage(URL.createObjectURL(new Blob([bytes as BlobPart], { type })));
  } catch (e) {
    log(`picture ${picked}: ${e}`);
    preview.innerHTML = "";
    error.textContent = "This picture could not be read. Try a PNG or JPG.";
    error.hidden = false;
    return;
  }
  const show = () => {
    png = cleanPicture(img, 1200, removeWhite.checked);
    preview.innerHTML = "";
    if (png) {
      const el = document.createElement("img");
      el.src = png;
      el.alt = "";
      preview.append(el);
    } else preview.innerHTML = `<span class="hint">Nothing left: the picture is all white.</span>`;
    save.disabled = !png;
  };
  show();
  removeWhite.addEventListener("change", show);
  save.addEventListener("click", async () => {
    if (!png) return;
    save.disabled = true;
    try {
      await addItem("picture", name.input.value.trim() || "Company chop", "", png);
      close();
      done();
    } catch (e) {
      error.textContent = String(e);
      error.hidden = false;
      save.disabled = false;
    }
  });
}

/** Text such as bank details, a name or an address. */
function textSheet(done: () => void): void {
  const { sheet, close } = openSheet("New text");
  const name = labelField("Name", "", "For example: Bank details");
  const label = document.createElement("label");
  label.textContent = "Text (as it should appear on the PDF)";
  const area = document.createElement("textarea");
  area.className = "field";
  area.maxLength = 2000;
  area.placeholder = "Bank:\nAccount name:\nAccount number:";
  label.append(area);
  sheet.append(name.label, label);
  const { save, cancel, error } = sheetButtons(sheet);
  save.disabled = true;
  area.addEventListener("input", () => (save.disabled = !area.value.trim()));
  cancel.addEventListener("click", close);
  save.addEventListener("click", async () => {
    save.disabled = true;
    try {
      const firstLine = area.value.trim().split("\n")[0].slice(0, 40);
      await addItem("text", name.input.value.trim() || firstLine, area.value.trim(), "");
      close();
      done();
    } catch (e) {
      error.textContent = String(e);
      error.hidden = false;
      save.disabled = false;
    }
  });
  name.input.focus();
}

// ---------- the panel ----------

/**
 * Fills the Saved panel and wires the Add buttons. `onPick` gets an item ready to place (or
 * null when the same item is clicked again); `onDrop` gets the window point where an item dragged
 * out of the panel was let go, once it is ready. Returns `setArmed` to mark the ready item.
 */
export function mountItems(
  list: HTMLElement,
  onPick: (ready: Ready | null) => void,
  onDrop: (x: number, y: number) => void,
): { setArmed: (key: string | null) => void } {
  let armedKey: string | null = null;
  const setArmed = (key: string | null) => {
    armedKey = key;
    for (const el of list.querySelectorAll<HTMLElement>(".sg-item")) {
      const on = el.dataset.key === key;
      el.classList.toggle("armed", on);
      el.querySelector(".sg-item-main")?.setAttribute("aria-pressed", String(on));
    }
  };

  let picking = 0; // the latest click wins when a slower picture finishes after it
  /** Readies the item (a second click on the ready one puts it away); true once it is ready. */
  const pick = async (key: string, make: () => Promise<Ready>, toggle = true): Promise<boolean> => {
    const mine = ++picking;
    if (armedKey === key) {
      if (!toggle) return true;
      setArmed(null);
      onPick(null);
      return false;
    }
    try {
      const ready = await make();
      if (mine !== picking) return false;
      setArmed(key);
      onPick(ready);
      return true;
    } catch (e) {
      log(`pick ${key}: ${e}`);
      return false;
    }
  };

  /** Dragging a card out of the panel: a label follows the pointer; letting go places the item there. */
  const dragOut = (main: HTMLButtonElement, key: string, label: string, make: () => Promise<Ready>): (() => boolean) => {
    let dragged = false;
    main.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      dragged = false; // a drag whose click never came does not swallow this one
      const sx = e.clientX;
      const sy = e.clientY;
      let ghost: HTMLElement | null = null;
      let ready: Promise<boolean> = Promise.resolve(false);
      main.setPointerCapture(e.pointerId);
      const move = (ev: PointerEvent) => {
        if (!ghost) {
          if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < 6) return;
          ghost = document.createElement("div");
          ghost.className = "sg-ghost";
          ghost.textContent = label;
          document.body.append(ghost);
          document.body.classList.add("sg-dragging");
          dragged = true;
          ready = pick(key, make, false);
        }
        ghost.style.left = `${ev.clientX}px`;
        ghost.style.top = `${ev.clientY}px`;
      };
      const end = async (ev: PointerEvent) => {
        main.removeEventListener("pointermove", move);
        main.removeEventListener("pointerup", end);
        main.removeEventListener("pointercancel", end);
        if (!ghost) return;
        ghost.remove();
        document.body.classList.remove("sg-dragging");
        if (ev.type === "pointerup" && (await ready)) onDrop(ev.clientX, ev.clientY);
      };
      main.addEventListener("pointermove", move);
      main.addEventListener("pointerup", end);
      main.addEventListener("pointercancel", end);
    });
    // The click that follows a drag is not a click.
    return () => {
      const was = dragged;
      dragged = false;
      return was;
    };
  };

  const card = (key: string, label: string, thumb: HTMLElement | null, make: () => Promise<Ready>): HTMLElement => {
    const el = document.createElement("div");
    el.className = "sg-item";
    el.dataset.key = key;
    const main = button("sg-item-main", "");
    main.title = `Click or drag onto the page to place ${label}`;
    main.setAttribute("aria-pressed", "false");
    const name = document.createElement("span");
    name.className = "sg-item-label";
    name.textContent = label;
    if (thumb) main.append(thumb);
    main.append(name);
    const wasDrag = dragOut(main, key, label, make);
    main.addEventListener("click", () => {
      if (!wasDrag()) void pick(key, make);
    });
    el.append(main);
    return el;
  };

  const dateCard = (): HTMLElement => {
    const saved = localStorage.getItem(DATE_KEY) as DateFormat | null;
    let format: DateFormat = saved && DATE_FORMATS.includes(saved) ? saved : DATE_FORMATS[0];
    const make = async (): Promise<Ready> => {
      const pic = await textPicture(formatDate(new Date(), format));
      return { label: "Today's date", ...pic };
    };
    // No preview: the format list already shows the date as it will be placed.
    const el = card("date", "Today's date", null, make);
    const select = document.createElement("select");
    select.className = "select";
    select.setAttribute("aria-label", "Date format");
    for (const f of DATE_FORMATS) {
      const o = document.createElement("option");
      o.value = f;
      o.textContent = formatDate(new Date(), f);
      select.append(o);
    }
    select.value = format;
    select.addEventListener("change", () => {
      format = select.value as DateFormat;
      localStorage.setItem(DATE_KEY, format);
      // A new format for the date being placed: get it ready again.
      if (armedKey === "date") void make().then(onPick);
    });
    el.append(select);
    return el;
  };

  const itemCard = (item: Item): HTMLElement => {
    const thumb = document.createElement("span");
    thumb.className = "sg-thumb";
    let make: () => Promise<Ready>;
    if (item.kind === "text") {
      thumb.classList.add("sg-thumb-text");
      thumb.textContent = item.text;
      make = async () => ({ label: item.label, ...(await textPicture(item.text)) });
    } else {
      const img = document.createElement("img");
      img.src = item.image;
      img.alt = "";
      img.draggable = false; // the card itself drags (onto the page), not the picture
      thumb.append(img);
      make = async () => {
        const loaded = await loadImage(item.image);
        const size = startSize(loaded.naturalWidth, loaded.naturalHeight, item.kind === "signature" ? 150 : 100);
        return { label: item.label, png: item.image, ...size };
      };
    }
    const el = card(`item-${item.id}`, item.label || "Untitled", thumb, make);
    // Delete: the first click asks, a second one within 3 s deletes.
    const del = button("icon-btn sg-item-del", "×");
    del.setAttribute("aria-label", `Delete ${item.label}`);
    del.title = "Delete";
    let timer = 0;
    del.addEventListener("click", async () => {
      if (!del.classList.contains("ask")) {
        del.classList.add("ask");
        del.textContent = "Delete?";
        timer = window.setTimeout(() => {
          del.classList.remove("ask");
          del.textContent = "×";
        }, 3000);
        return;
      }
      clearTimeout(timer);
      try {
        await invoke("sign_item_delete", { id: item.id });
        if (armedKey === `item-${item.id}`) {
          setArmed(null);
          onPick(null);
        }
        await refresh();
      } catch (e) {
        log(`delete ${item.id}: ${e}`);
      }
    });
    el.append(del);
    return el;
  };

  async function refresh(): Promise<void> {
    let items: Item[] = [];
    try {
      items = await invoke<Item[]>("sign_items");
    } catch (e) {
      log(`list: ${e}`);
    }
    const cards = [dateCard(), ...items.map(itemCard)];
    if (!items.length) {
      const p = document.createElement("p");
      p.className = "sg-empty-items";
      p.textContent = "Add your signature, company chop or bank details below. They stay on this computer.";
      cards.push(p);
    }
    list.replaceChildren(...cards);
    setArmed(armedKey);
  }

  const refreshSoon = () => void refresh();
  document.getElementById("add-signature")!.addEventListener("click", () => signatureSheet(refreshSoon));
  document.getElementById("add-picture")!.addEventListener("click", () => void pictureSheet(refreshSoon));
  document.getElementById("add-text")!.addEventListener("click", () => textSheet(refreshSoon));
  void refresh();
  return { setArmed };
}
