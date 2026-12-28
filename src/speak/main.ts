// The speak-to-type bar. Rust (src-tauri/src/voice/speak.rs) owns what is going on and sends
// numbered views; this page draws the current one and reports its size, and Rust shows the window.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "../styles.css";
import "../features/notes/voice-indicator.css";
import "./speak.css";
import { downloadLine, downloadPart } from "../features/notes/download";
import { formatCombo } from "../shortcuts/combo";
import { isMac } from "../shortcuts/current";
import { languageName } from "../features/notes/languages";
import { barScales, clock, meterState, onLevel, type Meter } from "../features/notes/voice-meter";

type View = { n: number } & (
  | { kind: "hidden" }
  | { kind: "listening"; language: string }
  | { kind: "writing" }
  | { kind: "downloading"; done: number; total: number }
  | { kind: "ready"; combo: string }
  | { kind: "message"; text: string; button: "accessibility" | "microphone" | null }
);

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const bar = $("bar");
const bars = $("bars");
const dots = $("dots");
const text = $("text");
const info = $("info");
const progress = $("progress");
const action = $<HTMLButtonElement>("action");
const close = $<HTMLButtonElement>("close");

let view: View = { n: -1, kind: "hidden" };
let meter: Meter | null = null;
let shown = "";

const log = (message: string) => void invoke("app_log", { level: "error", message: `speak: ${message}` }).catch(() => {});

function draw(): void {
  const listening = view.kind === "listening";
  const silent = listening && meter !== null && meterState(meter, Date.now()) === "silent";
  bars.hidden = !listening || silent;
  dots.hidden = view.kind !== "writing";
  info.hidden = !(listening || view.kind === "downloading") || silent;
  progress.hidden = view.kind !== "downloading";
  close.hidden = !(listening || (view.kind === "message" && view.button));
  action.hidden = !(listening || (view.kind === "message" && view.button));
  bar.classList.toggle("plain", close.hidden);
  action.classList.toggle("primary", !silent);
  if (view.kind === "listening") {
    text.textContent = silent ? "No sound. Check your mic." : "Listening";
    info.textContent = `${languageName(view.language)} · ${clock(Date.now() - (meter?.since ?? Date.now()))}`;
    action.textContent = "Done";
  } else if (view.kind === "writing") {
    text.textContent = "Writing";
  } else if (view.kind === "downloading") {
    text.textContent = "Voice is still downloading";
    info.textContent = downloadLine(view);
    progress.querySelector("i")!.style.width = `${downloadPart(view) * 100}%`;
  } else if (view.kind === "ready") {
    text.textContent = `Voice is ready. Press ${formatCombo(view.combo, isMac, true)} and speak.`;
  } else if (view.kind === "message") {
    text.textContent = view.text;
    action.textContent = "Open Mac settings";
  }
  if (view.kind !== "hidden") report();
}

/** Tells Rust the size of what is drawn, once per view and size. */
function report(): void {
  const { width, height } = bar.getBoundingClientRect();
  // The body's 1px border on each side.
  const size = [Math.ceil(width) + 2, Math.ceil(height) + 2];
  const key = `${view.n}:${size}`;
  if (key === shown) return;
  shown = key;
  invoke("voice_speak_show", { n: view.n, width: size[0], height: size[1] }).catch((e) => log(`show failed: ${e}`));
}

function set(next: View): void {
  if (next.n < view.n) return;
  if (next.n !== view.n) meter = next.kind === "listening" ? { since: Date.now(), lastEventAt: null, lastSoundAt: null } : null;
  view = next;
  draw();
}

action.addEventListener("click", () => {
  const call = view.kind === "message"
    ? invoke("voice_speak_permission", { button: view.button })
    : invoke("voice_speak_done");
  call.catch((e) => log(`button: ${e}`));
});
close.addEventListener("click", () => void invoke("voice_speak_cancel").catch((e) => log(`cancel: ${e}`)));

void listen<number>("voice://level", (e) => {
  if (!meter) return;
  meter = onLevel(meter, e.payload, Date.now());
  const scales = barScales(e.payload);
  bars.querySelectorAll("i").forEach((el, i) => (el.style.transform = `scaleY(${scales[i].toFixed(2)})`));
});
void listen<{ done: number; total: number }>("voice://download", (e) => {
  if (view.kind !== "downloading") return;
  view = { ...view, ...e.payload };
  draw();
});
window.setInterval(() => view.kind === "listening" && draw(), 250);

void (async () => {
  // Measured once the font is in, or the bar would be the wrong width. Asked for by name: on a
  // page without text yet nothing has requested it.
  await Promise.all(["400", "500"].map((w) => document.fonts.load(`${w} 13px "IBM Plex Sans"`)));
  await listen<View>("speak://view", (e) => set(e.payload));
  set(await invoke<View>("voice_speak_view"));
})().catch((e) => log(`start: ${e}`));
