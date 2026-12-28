// Settings > Voice to text: the switch (with the one-time model download), the language spoken and
// how Chinese is written. The shell puts an empty <section id="settings-voice"> in the Settings
// sheet and calls mountVoiceSettings(el) once. Rust: the voice_* commands in
// src-tauri/src/voice.rs. The Notes mic uses the same settings (index.ts).
import { Channel, invoke } from "@tauri-apps/api/core";
import { icon } from "../../icons";
import { downloadLine, downloadPart, type Progress } from "./download";
import { MAIN, MORE } from "./languages";

type VoiceStatus = {
  enabled: boolean;
  installed: boolean;
  downloading: boolean;
  doneBytes: number;
  totalBytes: number;
  language: string;
  script: "traditional" | "simplified";
};

const mb = (bytes: number) => Math.round(bytes / 1_000_000);

function log(level: "info" | "warn" | "error", message: string): void {
  invoke("app_log", { level, message: `voice settings: ${message}` }).catch(() => {});
}

const options = (list: [string, string][]) => list.map(([value, name]) => `<option value="${value}">${name}</option>`).join("");

export function mountVoiceSettings(el: HTMLElement): void {
  el.innerHTML = `
    <h3 class="sheet-section">${icon("mic")}Voice to text</h3>
    <div class="setting">
      <span class="setting-label">Speak to type<span class="hint voice-hint" role="status"></span></span>
      <button class="btn voice-retry" type="button" hidden>Retry</button>
      <input class="switch voice-switch" type="checkbox" role="switch" aria-label="Speak to type" />
    </div>
    <div class="voice-progress" role="progressbar" aria-label="Voice download" aria-valuemin="0" aria-valuemax="100" hidden><i></i></div>
    <p class="setting-error voice-error" role="alert" hidden></p>
    <label class="setting voice-more" hidden><span>Language I speak</span>
      <select class="select voice-language">${options(MAIN)}<optgroup label="More languages">${options(MORE)}</optgroup></select></label>
    <label class="setting voice-more" hidden><span>Chinese writing</span>
      <select class="select voice-script"><option value="traditional">Traditional 繁體</option><option value="simplified">Simplified 简体</option></select></label>`;

  const sw = el.querySelector<HTMLInputElement>(".voice-switch")!;
  const hint = el.querySelector<HTMLElement>(".voice-hint")!;
  const retry = el.querySelector<HTMLButtonElement>(".voice-retry")!;
  const error = el.querySelector<HTMLElement>(".voice-error")!;
  const bar = el.querySelector<HTMLElement>(".voice-progress")!;
  const more = el.querySelectorAll<HTMLElement>(".voice-more");
  const language = el.querySelector<HTMLSelectElement>(".voice-language")!;
  const script = el.querySelector<HTMLSelectElement>(".voice-script")!;
  /** This page is following a download it started. */
  let downloading = false;

  const showError = (message: string | null, canRetry = false) => {
    error.textContent = message ?? "";
    error.hidden = message === null;
    retry.hidden = !canRetry;
  };
  const progress = (p: Progress) => {
    const percent = Math.floor(downloadPart(p) * 100);
    hint.textContent = p.done >= p.total ? downloadLine(p) : `Downloading: ${downloadLine(p)}. You can close this window.`;
    bar.hidden = false;
    bar.setAttribute("aria-valuenow", String(percent));
    bar.querySelector("i")!.style.width = `${percent}%`;
  };

  async function download(total: number): Promise<void> {
    if (downloading) return;
    downloading = true;
    showError(null);
    progress({ done: 0, total });
    const channel = new Channel<Progress>();
    channel.onmessage = progress;
    let failed: string | null = null;
    let keys: string | null = null;
    try {
      keys = await invoke<string | null>("voice_download", { onProgress: channel });
    } catch (e) {
      log("error", `model download: ${e}`);
      failed = String(e);
    }
    downloading = false;
    await refresh();
    if (failed && sw.checked) showError(failed, true);
    else if (keys && sw.checked) showError(keys);
  }

  function show(s: VoiceStatus): void {
    sw.checked = s.enabled;
    language.value = s.language;
    script.value = s.script;
    more.forEach((row) => (row.hidden = !s.enabled));
    if (downloading) return;
    bar.hidden = true;
    if (s.installed) hint.textContent = "Downloaded. Works without internet.";
    else if (s.downloading) progress({ done: s.doneBytes, total: s.totalBytes });
    else hint.textContent = `Your words go into any app. Downloads ${mb(s.totalBytes)} MB once, then works without internet.`;
    if (s.enabled && !s.installed && !s.downloading) showError("The voice model isn't downloaded yet.", true);
    else if (!retry.hidden) showError(null);
  }

  const refresh = () =>
    invoke<VoiceStatus>("voice_status")
      .then((s) => (show(s), s))
      .catch((e) => (log("error", `status: ${e}`), null));

  sw.addEventListener("change", async () => {
    const on = sw.checked;
    showError(null);
    try {
      const keys = await invoke<string | null>("voice_set_enabled", { on });
      const s = await refresh();
      if (on && s && !s.installed && !s.downloading) void download(s.totalBytes);
      if (keys) showError(keys);
    } catch (e) {
      sw.checked = !on;
      showError(String(e));
    }
  });
  retry.addEventListener("click", async () => {
    const s = await refresh();
    if (s) void download(s.totalBytes);
  });
  const save = (select: HTMLSelectElement, command: string, key: string) =>
    select.addEventListener("change", () =>
      invoke(command, { [key]: select.value }).catch((e) => {
        showError(String(e));
        void refresh();
      }),
    );
  save(language, "voice_set_language", "language");
  save(script, "voice_set_script", "script");

  // Settings may be opened again later: show the current state whenever HL Desk is shown.
  window.addEventListener("focus", () => void refresh());
  void refresh();
}
