// Compress window (compress.html, label "compress"), opened by src-tauri/src/compress.rs from the
// main window's Compress button. Staff drop photos, videos or PDFs on the window or click the drop area to choose
// them, at Large (every pixel, lighter JPEG), Medium or Small; each becomes "<name> (small).jpg" next to the original (compress_files). A row shows the
// sizes, Copy (puts the file on the clipboard, to paste into a chat) and Show; dragging a row
// shares the small file. Esc or the close button hide the window.
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import "../styles.css";
import "./compress.css";
import { baseName, formatBytes, saved } from "./format";

type Done = { input: string; output: string | null; before: number; after: number; note: string | null };

const drop = document.getElementById("drop") as HTMLButtonElement;
const list = document.getElementById("list") as HTMLUListElement;
const log = (message: string) => void invoke("app_log", { level: "error", message: `compress: ${message}` }).catch(() => {});

const PHOTOS = ["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff"];
const VIDEOS = ["mp4", "mov", "m4v", "avi", "wmv", "3gp"];
const level = () => document.querySelector<HTMLInputElement>('input[name="level"]:checked')?.value ?? "medium";

/** A small square for the drag preview. */
function dragIcon(): string {
  const c = document.createElement("canvas");
  c.width = c.height = 32;
  const g = c.getContext("2d")!;
  g.fillStyle = "#2F4CC8";
  g.fillRect(0, 0, 32, 32);
  return c.toDataURL("image/png");
}

function row(name: string): { el: HTMLLIElement; set: (d: Done) => void } {
  const el = document.createElement("li");
  el.className = "cw-row";
  el.innerHTML = `<div class="cw-info"><div class="cw-name"></div><div class="cw-size"></div></div>`;
  const isVideo = VIDEOS.includes(name.split(".").pop()?.toLowerCase() ?? "");
  el.querySelector(".cw-size")!.textContent = isVideo ? "Compressing video… this can take a few minutes" : "Compressing…";
  el.querySelector(".cw-name")!.textContent = name;
  const size = el.querySelector<HTMLElement>(".cw-size")!;
  const set = (d: Done) => {
    if (!d.output) {
      size.textContent = d.note ?? "Not compressed.";
      return;
    }
    const out = d.output;
    size.innerHTML = `${formatBytes(d.before)} → <b>${formatBytes(d.after)}</b> (${saved(d.before, d.after)})`;
    const copy = document.createElement("button");
    copy.type = "button";
    copy.className = "btn";
    copy.textContent = "Copy";
    copy.addEventListener("click", () => {
      invoke("compress_copy", { path: out })
        .then(() => {
          copy.textContent = "Copied";
          setTimeout(() => (copy.textContent = "Copy"), 1500);
        })
        .catch((e) => log(`copy: ${e}`));
    });
    const show = document.createElement("button");
    show.type = "button";
    show.className = "btn";
    show.textContent = "Show";
    show.addEventListener("click", () => void invoke("compress_reveal", { path: out }).catch((e) => log(`show: ${e}`)));
    el.append(copy, show);
    // Moving the pointer while pressed on the row (not a button) starts a native file drag,
    // as the screenshot gallery does (HTML drag events are off while file drop is on).
    el.classList.add("cw-drag");
    let from: { x: number; y: number } | null = null;
    el.addEventListener("pointerdown", (e) => {
      if (e.button === 0 && !(e.target as HTMLElement).closest("button")) from = { x: e.clientX, y: e.clientY };
    });
    el.addEventListener("pointermove", (e) => {
      if (!from || !(e.buttons & 1) || Math.hypot(e.clientX - from.x, e.clientY - from.y) < 4) return;
      from = null;
      void startDrag({ item: [out], icon: dragIcon() });
    });
    el.addEventListener("pointerup", () => (from = null));
  };
  return { el, set };
}

async function compress(paths: string[]): Promise<void> {
  if (!paths.length) return;
  const lvl = level();
  // One call per file, so each row fills in as soon as its file is done.
  for (const path of paths) {
    const r = row(baseName(path));
    list.prepend(r.el);
    try {
      const [done] = await invoke<Done[]>("compress_files", { paths: [path], level: lvl });
      r.set(done);
    } catch (e) {
      log(`${path}: ${e}`);
      r.set({ input: path, output: null, before: 0, after: 0, note: "Could not compress this file." });
    }
  }
}

drop.addEventListener("click", async () => {
  const picked = await open({
    multiple: true,
    filters: [
      { name: "Photos, videos and PDFs", extensions: [...PHOTOS, ...VIDEOS, "pdf"] },
      { name: "Photos", extensions: PHOTOS },
      { name: "Videos", extensions: VIDEOS },
      { name: "PDFs", extensions: ["pdf"] },
    ],
  });
  if (picked) await compress(Array.isArray(picked) ? picked : [picked]);
});

void getCurrentWebview().onDragDropEvent((e) => {
  const t = e.payload.type;
  drop.classList.toggle("over", t === "enter" || t === "over");
  if (t === "drop") void compress(e.payload.paths);
});

const hide = () => void getCurrentWindow().hide();
document.getElementById("close")!.addEventListener("click", hide);
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape") hide();
});
