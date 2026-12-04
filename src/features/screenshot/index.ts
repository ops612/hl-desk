// Screenshot feature. Called once, the first time the Screenshot tab is shown.
// Rust side: src-tauri/src/screenshot.rs. Editor window: editor.html + src/editor/.
import { invoke } from "@tauri-apps/api/core";
import { pngUrl } from "../../png-url";
import { listen } from "@tauri-apps/api/event";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import { icon } from "../../icons";
import { mountPermission } from "./permission";
import { comboParts, formatCombo } from "../../shortcuts/combo";
import { watchShortcuts } from "../../shortcuts/current";
import "./screenshot.css";

type Shot = { id: number; path: string; createdAt: number; updatedAt: number };

const KEEP_MS = 24 * 60 * 60 * 1000;
const isMac = navigator.userAgent.includes("Mac");
const DEVICE_KEY = isMac ? "⌘⇧4" : "Print Screen";
const DEVICE_PARTS = isMac ? ["⌘", "⇧", "4"] : ["Print Screen"];
/** The capture shortcut (Settings > Shortcuts) as stored, e.g. "Ctrl+Shift+Digit2". */
let captureCombo = "";
/** The device key is chosen (Settings > Capture key). */
let device = false;

const keycaps = (parts: string[]) => parts.map((k) => `<kbd class="keycap">${k}</kbd>`).join("");
/** The capture card's keys: the configured one(s), as the old "or press" line had them. */
function cardKeys(): string {
  const own = keycaps(comboParts(captureCombo, isMac));
  return device ? `${keycaps(DEVICE_PARTS)}<span class="shot-or">or</span>${own}` : own;
}
/** The capture keys in the empty list's line. */
function keys(): string {
  const own = `<kbd>${formatCombo(captureCombo, isMac)}</kbd>`;
  return device ? `<kbd>${DEVICE_KEY}</kbd> or ${own}` : own;
}

// Thumbnail object URLs, keyed by "id:updatedAt" so an edited capture reloads.
const urls = new Map<string, string>();

export function mount(el: HTMLElement): void {
  el.innerHTML = `
    <div class="shot-card-capture">
      <span class="shot-tile">${icon("crop", 18)}</span>
      <p class="shot-title">Capture an area</p>
      <p class="hint shot-sub">Mark it up, translate it, drag it anywhere</p>
      <div class="shot-row">
        <button class="btn-primary shot-capture" type="button">Capture</button>
        <span class="shot-keys" aria-label="Shortcut"></span>
      </div>
    </div>
    <div class="shot-perm" role="alert" hidden></div>
    <p class="shot-error" role="alert" hidden></p>
    <div class="scroll">
      <div class="hint shot-label" hidden>Recent</div>
      <div class="shot-grid"></div>
    </div>
    <footer class="footer"><span>Drag a thumbnail to share</span><span>Kept 1 day</span></footer>`;
  const grid = el.querySelector<HTMLElement>(".shot-grid")!;
  const label = el.querySelector<HTMLElement>(".shot-label")!;
  const error = el.querySelector<HTMLElement>(".shot-error")!;
  const perm = el.querySelector<HTMLElement>(".shot-perm")!;

  const showError = (e: unknown) => {
    error.textContent = String(e);
    error.hidden = false;
  };

  el.querySelector(".shot-capture")!.addEventListener("click", () => {
    error.hidden = true;
    invoke("screenshot_capture").catch(showError);
  });

  // macOS Screen Recording (permission.ts): the card shows while it is not allowed or needs a
  // restart (only macOS asks), and when a capture stopped because of it (Rust checks before each
  // capture and sends this event).
  const permission = mountPermission(perm);
  if (isMac) permission.check();
  void listen("screenshot-permission", () => {
    error.hidden = true;
    permission.check();
  });

  // A failed capture (Rust shows this window and sends the message). One sent before this tab
  // was first opened is picked up with screenshot_last_error.
  const showFailure = (message: string) => showError(`Capture failed. ${message}`);
  void listen<string>("screenshot-error", (e) => showFailure(e.payload));
  invoke<string | null>("screenshot_last_error")
    .then((message) => message && showFailure(message))
    .catch(() => {});

  const refresh = () => render(grid, label).catch(showError);
  void listen("screenshot-changed", refresh);

  // The capture keys (Settings > Shortcuts and Settings > Capture key).
  const keysEl = el.querySelector<HTMLElement>(".shot-keys")!;
  const showKeys = () => {
    keysEl.innerHTML = cardKeys();
    void refresh();
  };
  const loadKeys = () =>
    invoke<{ key: string }>("screenshot_capture_settings")
      .then((s) => {
        device = s.key === "device";
        showKeys();
      })
      .catch(() => {});
  watchShortcuts((c) => {
    captureCombo = c.capture;
    showKeys();
  });
  void listen("screenshot-keys-changed", loadKeys);
  void loadKeys();
  setInterval(refresh, 60_000); // keeps "time left" current
  void refresh();
}

async function render(grid: HTMLElement, label: HTMLElement): Promise<void> {
  const shots = await invoke<Shot[]>("screenshot_list");
  label.hidden = shots.length === 0;
  if (shots.length === 0) {
    grid.innerHTML = `<p class="shot-empty">No screenshots yet.<br />Press ${keys()} or Capture, then drag over what you want.</p>`;
  } else {
    const cards = await Promise.all(shots.map(card));
    grid.replaceChildren(...cards);
  }
  // Free thumbnails that are no longer listed.
  const keep = new Set(shots.map(key));
  for (const [k, url] of urls) {
    if (!keep.has(k)) {
      URL.revokeObjectURL(url);
      urls.delete(k);
    }
  }
}

const key = (s: Shot) => `${s.id}:${s.updatedAt}`;

async function thumbUrl(shot: Shot): Promise<string> {
  let url = urls.get(key(shot));
  if (!url) {
    const bytes = await invoke<unknown>("screenshot_read", { id: shot.id });
    url = pngUrl(bytes);
    urls.set(key(shot), url);
  }
  return url;
}

function timeLeft(shot: Shot): string {
  const ms = shot.createdAt + KEEP_MS - Date.now();
  const hours = Math.floor(ms / 3_600_000);
  return hours >= 1 ? `${hours}h` : `${Math.max(1, Math.floor(ms / 60_000))}m`;
}

async function card(shot: Shot): Promise<HTMLElement> {
  const wrap = document.createElement("div");
  wrap.className = "shot-item";
  const button = document.createElement("button");
  button.type = "button";
  button.className = "shot-card";
  button.title = "Click to copy, drag to share";
  const img = document.createElement("img");
  img.alt = "Screenshot";
  img.draggable = false;
  img.src = await thumbUrl(shot);
  const left = document.createElement("span");
  left.className = "shot-left";
  left.textContent = timeLeft(shot);
  const done = document.createElement("span");
  done.className = "shot-copied";
  done.textContent = "Copied";
  done.hidden = true;
  button.append(img, left, done);
  const edit = document.createElement("button");
  edit.type = "button";
  edit.className = "shot-edit";
  edit.title = "Edit";
  edit.setAttribute("aria-label", "Edit screenshot");
  edit.innerHTML = icon("pencil", 13);
  edit.addEventListener("click", () => void invoke("screenshot_open", { id: shot.id }));
  wrap.append(button, edit);

  // A click copies it; moving the pointer while pressed starts a native file drag.
  let from: { x: number; y: number } | null = null;
  let dragged = false;
  button.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    from = { x: e.clientX, y: e.clientY };
    dragged = false;
  });
  button.addEventListener("pointermove", (e) => {
    if (!from || !(e.buttons & 1)) return;
    if (Math.hypot(e.clientX - from.x, e.clientY - from.y) < 4) return;
    from = null;
    dragged = true;
    void startDrag({ item: [shot.path], icon: dragIcon(img) });
  });
  button.addEventListener("pointerup", () => (from = null));
  let timer = 0;
  button.addEventListener("click", () => {
    if (dragged) return;
    invoke("screenshot_copy_shot", { id: shot.id })
      .then(() => {
        done.hidden = false;
        clearTimeout(timer);
        timer = window.setTimeout(() => (done.hidden = true), 1500);
      })
      .catch((e) => console.error("copy screenshot", e));
  });
  return wrap;
}

/** A small PNG of the thumbnail for the drag preview (a full-size screenshot would cover the screen). */
function dragIcon(img: HTMLImageElement): string {
  const scale = Math.min(1, 128 / Math.max(img.naturalWidth, img.naturalHeight, 1));
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(img.naturalWidth * scale));
  c.height = Math.max(1, Math.round(img.naturalHeight * scale));
  c.getContext("2d")!.drawImage(img, 0, 0, c.width, c.height);
  return c.toDataURL("image/png");
}
