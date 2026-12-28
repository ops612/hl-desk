//! Offline voice to text. On from Settings > Voice to text: the speech model (MODEL) is
//! downloaded once; then the "Speak to type" shortcut types what is said into any app
//! (voice/speak.rs) and the Notes mic (notes.rs notes_dictate) writes into the note. This file
//! records the default microphone (cpal); voice/engine.rs writes it down and voice/text.rs puts
//! Chinese in the chosen script. Nothing leaves the computer. Off, the Notes mic uses the
//! computer's own dictation.
//! Commands are named "voice_<name>" and routed here by lib.rs.

mod engine;
#[cfg(target_os = "macos")]
mod mac;
pub(crate) mod speak;
mod text;
mod typing;

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    FromSample, Sample, SizedSample,
};
use serde::Serialize;
use tauri::{
    ipc::{Channel, Invoke},
    path::BaseDirectory,
    AppHandle, Emitter, Manager,
};

use crate::{applog, settings, translate::ModelFile};

/// Qwen3-ASR 0.6B (Alibaba, Apache-2.0), converted for transcribe.cpp by the Handy project and
/// pinned to one commit. 30 languages, among them Cantonese, Mandarin and English. Swap the host
/// here; the size and sha256 must stay the file's.
pub(crate) const MODEL_URL: &str = "https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf/resolve/e4e16599b900eb0cb36e524514756bb92eb092b7/Qwen3-ASR-0.6B-Q4_K_M.gguf";
pub(crate) const MODEL: ModelFile = ModelFile {
    kind: "speech",
    name: "Qwen3-ASR-0.6B-Q4_K_M.gguf",
    size: 589_560_480,
    sha256: "5b58f32a58ffa2c8783e0b0963485623e286e6272d953dfc9e28bc3447dee0c0",
};
/// Silero VAD (MIT), the silence detector; bundled (tauri.conf.json resources).
pub(crate) const VAD_FILE: &str = "silero-vad-v6.2-F32.gguf";

/// Recording stops by itself after this long.
pub(crate) const MAX_RECORDING: Duration = Duration::from_secs(120);
/// While recording, the microphone level goes to the bars on screen this often.
const LEVEL_EVERY: Duration = Duration::from_millis(100);
/// Event with the peak (0..1) of the samples recorded since the last one.
const LEVEL_EVENT: &str = "voice://level";
/// Event with the model download's Progress, for the bar.
const DOWNLOAD_EVENT: &str = "voice://download";

const NO_MIC: &str = "No microphone found. Plug one in, or turn it on in your sound settings.";
#[cfg(not(target_os = "macos"))]
const NO_ACCESS: &str = "HL Desk can't use the microphone. Turn on Settings > Privacy > Microphone > Let desktop apps access your microphone.";
#[cfg(target_os = "macos")]
const NO_ACCESS: &str = "HL Desk can't use the microphone. Turn it on in System Settings > Privacy & Security > Microphone.";
#[cfg(not(target_os = "macos"))]
const SILENT: &str = "No sound was recorded. Check the microphone, and Settings > Privacy > Microphone > Let desktop apps access your microphone.";
#[cfg(target_os = "macos")]
const SILENT: &str = "No sound was recorded. Check the microphone, and System Settings > Privacy & Security > Microphone.";
const MISSING: &str = "The voice model isn't downloaded. Press Retry in Settings > Voice to text.";
const STILL_DOWNLOADING: &str = "The voice model is still downloading (Settings > Voice to text).";
#[cfg(target_os = "macos")]
const ASKING: &str = "Allow the microphone, then try again.";
pub(crate) const NO_WORDS: &str = "No words heard. Try again.";

static DOWNLOADING: AtomicBool = AtomicBool::new(false);
/// Bytes of the model downloaded so far, for the bar's "still downloading" line.
static DOWNLOADED: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    /// The Settings switch.
    enabled: bool,
    /// The model file is on disk.
    installed: bool,
    downloading: bool,
    done_bytes: u64,
    total_bytes: u64,
    /// "auto" or one of text::LANGUAGES.
    language: String,
    /// "traditional" or "simplified".
    script: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    done: u64,
    total: u64,
}

/// The Settings switch.
fn enabled(app: &AppHandle) -> bool {
    settings::offline_voice(app)
}

/// Switched on and downloaded: the Notes mic records here.
pub(crate) fn ready(app: &AppHandle) -> bool {
    enabled(app) && installed(app)
}

/// Whether "Speak to type" takes its keys: ready, or downloading (the bar then says how far).
pub(crate) fn wants_keys(app: &AppHandle) -> bool {
    enabled(app) && (installed(app) || DOWNLOADING.load(Ordering::SeqCst))
}

/// The chosen language, "auto" when the saved one is not known.
fn language(app: &AppHandle) -> String {
    let saved = settings::voice_language(app);
    if text::LANGUAGES.contains(&saved.as_str()) {
        saved
    } else {
        "auto".into()
    }
}

fn script(app: &AppHandle) -> String {
    let saved = settings::voice_script(app);
    if text::SCRIPTS.contains(&saved.as_str()) {
        saved
    } else {
        text::SCRIPTS[0].into()
    }
}

fn models_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("models"))
}

fn model_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(models_dir(app)?.join("speech").join(MODEL.name))
}

/// The file is there with its pinned size (its sha256 was checked when it was downloaded).
fn installed(app: &AppHandle) -> bool {
    model_path(app).is_ok_and(|p| std::fs::metadata(p).is_ok_and(|m| m.len() == MODEL.size))
}

fn vad_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().resolve(VAD_FILE, BaseDirectory::Resource).map_err(|e| e.to_string())
}

fn status(app: &AppHandle) -> Status {
    let installed = installed(app);
    Status {
        enabled: enabled(app),
        installed,
        downloading: DOWNLOADING.load(Ordering::SeqCst),
        done_bytes: if installed { MODEL.size } else { DOWNLOADED.load(Ordering::SeqCst) },
        total_bytes: MODEL.size,
        language: language(app),
        script: script(app),
    }
}

#[tauri::command]
fn voice_status(app: AppHandle) -> Status {
    status(&app)
}

/// The switch. Turning it on also claims the "Speak to type" shortcut; an error (another app
/// holds the keys) leaves the switch on, as the Notes mic works and the keys can be changed.
#[tauri::command]
async fn voice_set_enabled(app: AppHandle, on: bool) -> Result<Option<String>, String> {
    settings::set_offline_voice(&app, on)?;
    applog::info(&format!("voice: voice to text {}", if on { "on" } else { "off" }));
    if !on {
        speak::cancel(&app);
    }
    Ok(crate::shortcuts::update_speak(&app).err())
}

#[tauri::command]
fn voice_set_language(app: AppHandle, language: String) -> Result<(), String> {
    if language != "auto" && !text::LANGUAGES.contains(&language.as_str()) {
        return Err(format!("unknown language {language}"));
    }
    applog::info(&format!("voice: language {language}"));
    settings::set_voice_language(&app, &language)
}

#[tauri::command]
fn voice_set_script(app: AppHandle, script: String) -> Result<(), String> {
    if !text::SCRIPTS.contains(&script.as_str()) {
        return Err(format!("unknown script {script}"));
    }
    applog::info(&format!("voice: Chinese script {script}"));
    settings::set_voice_script(&app, &script)
}

/// Downloads the model (progress on `on_progress`). Ok at once when it is already there; with a
/// line for Settings when the "Speak to type" keys could not be taken.
#[tauri::command]
async fn voice_download(app: AppHandle, on_progress: Channel<Progress>) -> Result<Option<String>, String> {
    if installed(&app) {
        let _ = on_progress.send(Progress { done: MODEL.size, total: MODEL.size });
        return Ok(None);
    }
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("The voice model is already downloading.".into());
    }
    // What an earlier try left, so an early press shows the right amount from the start.
    let part = model_path(&app).ok().and_then(|p| std::fs::metadata(p.with_file_name(format!("{}.part", MODEL.name))).ok());
    DOWNLOADED.store(part.map_or(0, |m| m.len()), Ordering::SeqCst);
    // Takes away "The voice download stopped" if it is still on screen.
    speak::cancel(&app);
    let _ = crate::shortcuts::update_speak(&app);
    applog::info(&format!("voice: downloading {} ({} bytes) from {MODEL_URL}", MODEL.name, MODEL.size));
    let result = async {
        let target = model_path(&app)?;
        let dir = target.parent().ok_or("no model folder")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        let client = crate::translate::http_client()?;
        let report = |done: u64| {
            DOWNLOADED.store(done, Ordering::SeqCst);
            let progress = Progress { done, total: MODEL.size };
            let _ = app.emit(DOWNLOAD_EVENT, progress.clone());
            let _ = on_progress.send(progress);
        };
        crate::translate::download_file(&client, dir, MODEL_URL, &MODEL, &report).await
    }
    .await;
    DOWNLOADING.store(false, Ordering::SeqCst);
    let keys = crate::shortcuts::update_speak(&app).err();
    // Switched off meanwhile: nobody waits for it.
    if enabled(&app) {
        speak::download_ended(&app, result.is_ok(), keys.is_none());
    }
    match result {
        Ok(()) => {
            applog::info("voice: model downloaded");
            // The English-only model of 0.1.9 to 0.1.19 is not used any more.
            if let Ok(old) = models_dir(&app).map(|d| d.join("whisper").join("ggml-base.en.bin")) {
                if old.exists() && std::fs::remove_file(&old).is_ok() {
                    applog::info("voice: the old English model was removed");
                }
            }
            Ok(keys)
        }
        Err(e) => {
            applog::error(&format!("voice: model download failed: {e}"));
            Err(format!("Download failed: {e}"))
        }
    }
}

/// Notes: stops the recording and returns what was said.
#[tauri::command]
async fn voice_stop(app: AppHandle) -> Result<String, String> {
    let text = stop(&app).await?;
    if text.is_empty() {
        return Err(NO_WORDS.into());
    }
    Ok(text)
}

/// Stops the recording and throws it away (the note was closed, or Stop came while the
/// microphone was still opening). Async, so it never runs on the main thread.
#[tauri::command]
async fn voice_cancel() {
    cancel();
}

/// Test hook (no window): `hl-desk.exe --voice-test <model.gguf> <16 kHz mono wav>...` writes down
/// each recording with the engine and silence detector installed next to the app, one line per
/// file, to <temp>/hl-desk-voice-test.txt, then the app exits. CI runs the installed app with it.
pub fn cli_test(args: &[String]) -> bool {
    let Some(at) = args.iter().position(|a| a == "--voice-test") else { return false };
    let model = PathBuf::from(args.get(at + 1).cloned().unwrap_or_default());
    let vad = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(VAD_FILE))).unwrap_or_default();
    let mut lines = Vec::new();
    for path in args.iter().skip(at + 2) {
        let result = hound::WavReader::open(path).map_err(|e| e.to_string()).and_then(|mut wav| {
            let pcm: Vec<f32> = wav.samples::<i16>().flatten().map(|s| s as f32 / 32768.0).collect();
            let start = Instant::now();
            let heard = engine::transcribe(&model, &vad, &pcm, None)?;
            let text = text::finish(&heard.text, heard.language.as_deref(), text::SCRIPTS[0]);
            Ok(format!("{} ms of audio | {} ms | {text}", pcm.len() / 16, start.elapsed().as_millis()))
        });
        lines.push(format!("{path} | {}", result.unwrap_or_else(|e| format!("ERROR {e}"))));
    }
    let _ = std::fs::write(std::env::temp_dir().join("hl-desk-voice-test.txt"), lines.join("\n"));
    true
}

pub fn commands() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        voice_status,
        voice_set_enabled,
        voice_set_language,
        voice_set_script,
        voice_download,
        voice_stop,
        voice_cancel,
        speak::voice_speak_view,
        speak::voice_speak_show,
        speak::voice_speak_done,
        speak::voice_speak_cancel,
        speak::voice_speak_permission
    ]
}

/// The recording slot, apart from the audio so its start / stop / cancel races can be tested.
/// A start takes a ticket (`begin`) and only keeps its recording (`opened`) if no stop or cancel
/// came while the microphone was opening; a recording that ended by itself is replaced.
struct Slot<R> {
    ticket: u64,
    starting: Option<u64>,
    rec: Option<R>,
}

impl<R> Slot<R> {
    const fn new() -> Self {
        Slot { ticket: 0, starting: None, rec: None }
    }

    /// A start may begin: nothing starting, and no recording still running (`finished` says
    /// whether the one held ended by itself, for example after 120 s). Returns its ticket.
    fn begin(&mut self, finished: impl FnOnce(&R) -> bool) -> Option<u64> {
        if self.starting.is_some() {
            return None;
        }
        if let Some(rec) = &self.rec {
            if !finished(rec) {
                return None;
            }
            self.rec = None;
        }
        self.ticket += 1;
        self.starting = Some(self.ticket);
        Some(self.ticket)
    }

    /// The microphone opened: keeps `rec`, or gives it back (to be stopped) when a stop or
    /// cancel came meanwhile.
    fn opened(&mut self, ticket: u64, rec: R) -> Result<(), R> {
        if self.starting == Some(ticket) {
            self.starting = None;
            self.rec = Some(rec);
            Ok(())
        } else {
            Err(rec)
        }
    }

    /// The start failed or timed out.
    fn failed(&mut self, ticket: u64) {
        if self.starting == Some(ticket) {
            self.starting = None;
        }
    }

    /// Stop or cancel: takes the running recording; a start still opening is called off.
    fn take(&mut self) -> Option<R> {
        self.starting = None;
        self.rec.take()
    }
}

// ---------- recording ----------

/// Mono samples at the microphone's own rate.
struct Captured {
    samples: Vec<f32>,
    rate: u32,
}

/// A recording: its thread owns the cpal stream until `stop` is sent or dropped (or
/// MAX_RECORDING passes), then sends the samples on `done`.
struct Recording {
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<Captured>,
}

static RECORDING: Mutex<Slot<Recording>> = Mutex::new(Slot::new());

/// Its thread has ended (sent its samples or gone): the recording stopped by itself.
fn finished(rec: &Recording) -> bool {
    !matches!(rec.done.try_recv(), Err(mpsc::TryRecvError::Empty))
}

/// Turns a cpal error into a message for the user (access denied, no device, or the error).
fn mic_error(e: &cpal::Error) -> String {
    let text = e.to_string();
    let lower = text.to_lowercase();
    applog::error(&format!("voice: microphone error ({:?}): {text}", e.kind()));
    if e.kind() == cpal::ErrorKind::PermissionDenied
        || lower.contains("0x80070005")
        || lower.contains("access is denied")
        || lower.contains("access denied")
    {
        NO_ACCESS.into()
    } else if e.kind() == cpal::ErrorKind::DeviceNotAvailable {
        NO_MIC.into()
    } else {
        format!("Could not start the microphone: {text}")
    }
}

/// The input stream; each callback downmixes to mono into `buf`, which was allocated for
/// `max` samples up front and is never grown.
fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    buf: Arc<Mutex<Vec<f32>>>,
    max: usize,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| {
            let mut buf = lock(&buf);
            for frame in data.chunks(channels) {
                if buf.len() >= max {
                    break;
                }
                let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                buf.push(sum / frame.len() as f32);
            }
        },
        |e| applog::warn(&format!("voice: microphone stream: {e}")),
        None,
    )
}

/// Opens the default microphone and starts it. Returns the stream, its buffer and rate.
fn open_mic() -> Result<(cpal::Stream, Arc<Mutex<Vec<f32>>>, u32), String> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or_else(|| {
        applog::error("voice: no default input device");
        NO_MIC.to_string()
    })?;
    let config = device.default_input_config().map_err(|e| mic_error(&e))?;
    let rate = config.sample_rate();
    applog::info(&format!(
        "voice: microphone {} Hz, {} channel(s), {:?}",
        rate,
        config.channels(),
        config.sample_format()
    ));
    let max = rate as usize * (MAX_RECORDING.as_secs() as usize + 1);
    let buf = Arc::new(Mutex::new(Vec::<f32>::with_capacity(max)));
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let stream = match format {
        cpal::SampleFormat::F32 => build_stream::<f32>(&device, config, buf.clone(), max),
        cpal::SampleFormat::I16 => build_stream::<i16>(&device, config, buf.clone(), max),
        cpal::SampleFormat::I32 => build_stream::<i32>(&device, config, buf.clone(), max),
        cpal::SampleFormat::U16 => build_stream::<u16>(&device, config, buf.clone(), max),
        other => return Err(format!("The microphone's sample format ({other}) is not supported.")),
    }
    .map_err(|e| mic_error(&e))?;
    stream.play().map_err(|e| mic_error(&e))?;
    Ok((stream, buf, rate))
}

/// Starts recording from the default microphone (Notes mic, speak to type).
pub(crate) fn start(app: &AppHandle) -> Result<(), String> {
    if !installed(app) {
        let downloading = DOWNLOADING.load(Ordering::SeqCst);
        applog::error(&format!("voice: model missing (downloading: {downloading})"));
        return Err(if downloading { STILL_DOWNLOADING } else { MISSING }.into());
    }
    #[cfg(target_os = "macos")]
    match mac::microphone() {
        mac::Microphone::Allowed => {}
        mac::Microphone::Asking => return Err(ASKING.into()),
        mac::Microphone::Denied => return Err(NO_ACCESS.into()),
    }
    // The lock is held only for these quick steps, never while the microphone opens.
    let ticket = lock(&RECORDING).begin(finished).ok_or("Already listening.")?;
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let (done_tx, done_rx) = mpsc::channel::<Captured>();
    let app = app.clone();
    std::thread::spawn(move || {
        let (stream, buf, rate) = match open_mic() {
            Ok(opened) => opened,
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };
        let _ = ready_tx.send(Ok(()));
        // Stop sent, or the Recording dropped (start timed out or was called off): stop now.
        // Meanwhile, every LEVEL_EVERY, send the level of what came in since the last tick.
        let deadline = Instant::now() + MAX_RECORDING;
        let mut seen = 0usize;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                applog::info("voice: recording reached its limit and stopped");
                break;
            }
            match stop_rx.recv_timeout(LEVEL_EVERY.min(left)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let level = {
                        let buf = lock(&buf);
                        let peak = buf[seen.min(buf.len())..].iter().fold(0f32, |m, s| m.max(s.abs()));
                        seen = buf.len();
                        peak.min(1.0)
                    };
                    let _ = app.emit(LEVEL_EVENT, level);
                }
                _ => break,
            }
        }
        drop(stream);
        let samples = std::mem::take(&mut *lock(&buf));
        let _ = done_tx.send(Captured { samples, rate });
    });
    let rec = Recording { stop: stop_tx, done: done_rx };
    match ready_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(())) => match lock(&RECORDING).opened(ticket, rec) {
            Ok(()) => {
                applog::info("voice: recording");
                Ok(())
            }
            Err(rec) => {
                let _ = rec.stop.send(());
                applog::info("voice: stopped while the microphone was opening");
                Err("Stopped.".into())
            }
        },
        Ok(Err(e)) => {
            lock(&RECORDING).failed(ticket);
            Err(e)
        }
        Err(_) => {
            lock(&RECORDING).failed(ticket);
            let _ = rec.stop.send(());
            applog::error("voice: the microphone did not open within 10 s");
            Err("The microphone did not start.".into())
        }
    }
}

pub(crate) fn cancel() {
    let rec = lock(&RECORDING).take();
    if let Some(rec) = rec {
        let _ = rec.stop.send(());
        applog::info("voice: recording cancelled");
    }
}

/// Stops the recording and writes it down (on a background thread). Empty: nobody spoke.
pub(crate) async fn stop(app: &AppHandle) -> Result<String, String> {
    let rec = lock(&RECORDING).take().ok_or("Not listening.")?;
    let _ = rec.stop.send(());
    let (path, vad) = (model_path(app)?, vad_path(app)?);
    let (language, script) = (language(app), script(app));
    tauri::async_runtime::spawn_blocking(move || {
        let Captured { samples, rate } = rec
            .done
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "The recording was lost.".to_string())?;
        let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        let ms = samples.len() as u64 * 1000 / rate.max(1) as u64;
        applog::info(&format!("voice: recording {ms} ms at {rate} Hz, peak {peak:.4}"));
        if samples.is_empty() || peak < 1e-4 {
            return Err(SILENT.into());
        }
        let chosen = (language != "auto").then_some(language.as_str());
        let heard = engine::transcribe(&path, &vad, &to_16k(&samples, rate), chosen)?;
        Ok(text::finish(&heard.text, heard.language.as_deref(), &script))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Mono samples at `rate` to 16 kHz: each output sample is the mean of the input samples
/// around it (a box filter as the low-pass). From 48 kHz that is exactly 3 samples per
/// output sample (tested), which is enough against aliasing for speech.
fn to_16k(input: &[f32], rate: u32) -> Vec<f32> {
    if rate == 16_000 || input.is_empty() {
        return input.to_vec();
    }
    let ratio = rate as f64 / 16_000.0;
    let n = (input.len() as f64 / ratio).floor() as usize;
    let half = (ratio / 2.0).max(0.5);
    (0..n)
        .map(|i| {
            let center = (i as f64 + 0.5) * ratio;
            let lo = ((center - half).floor().max(0.0) as usize).min(input.len() - 1);
            let hi = ((center + half).ceil() as usize).clamp(lo + 1, input.len());
            input[lo..hi].iter().sum::<f32>() / (hi - lo) as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_manifest_is_pinned() {
        assert!(MODEL_URL.contains("/resolve/e4e16599b900eb0cb36e524514756bb92eb092b7/"));
        assert!(MODEL_URL.ends_with(MODEL.name));
        assert_eq!(MODEL.sha256.len(), 64);
    }

    #[test]
    fn resamples_48k_to_16k() {
        let input: Vec<f32> = (0..48_000).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin()).collect();
        let out = to_16k(&input, 48_000);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|s| s.abs() <= 1.0));
        let flat = to_16k(&[0.5; 44_100], 44_100);
        assert_eq!(flat.len(), 16_000);
        assert!(flat.iter().all(|s| (s - 0.5).abs() < 1e-6));
        assert_eq!(to_16k(&[0.1, 0.2], 16_000), vec![0.1, 0.2]);
        // 48 kHz: each output is the mean of exactly 3 input samples, in order.
        let ramp: Vec<f32> = (0..30).map(|i| i as f32).collect();
        let out = to_16k(&ramp, 48_000);
        assert_eq!(out.len(), 10);
        for (i, s) in out.iter().enumerate() {
            assert!((s - (3 * i + 1) as f32).abs() < 1e-5, "sample {i}: {s}");
        }
    }

    #[test]
    fn one_start_at_a_time() {
        let mut slot: Slot<&str> = Slot::new();
        let t = slot.begin(|_| false).expect("first start");
        assert!(slot.begin(|_| false).is_none(), "a second start while opening");
        assert!(slot.opened(t, "rec").is_ok());
        assert!(slot.begin(|_| false).is_none(), "a start while recording");
        assert_eq!(slot.take(), Some("rec"));
        assert!(slot.begin(|_| false).is_some(), "a start after stop");
    }

    #[test]
    fn stop_while_opening_calls_the_start_off() {
        let mut slot: Slot<&str> = Slot::new();
        let t = slot.begin(|_| false).unwrap();
        assert_eq!(slot.take(), None, "nothing recorded yet");
        assert_eq!(slot.opened(t, "rec"), Err("rec"), "the opened recording is handed back to stop");
        assert!(slot.begin(|_| false).is_some(), "not stuck");
    }

    #[test]
    fn a_stale_start_cannot_take_a_newer_slot() {
        let mut slot: Slot<&str> = Slot::new();
        let old = slot.begin(|_| false).unwrap();
        slot.take();
        let new = slot.begin(|_| false).unwrap();
        assert_eq!(slot.opened(old, "old"), Err("old"));
        assert!(slot.opened(new, "new").is_ok());
    }

    #[test]
    fn failed_start_frees_the_slot() {
        let mut slot: Slot<&str> = Slot::new();
        let t = slot.begin(|_| false).unwrap();
        slot.failed(t);
        assert!(slot.begin(|_| false).is_some());
    }

    #[test]
    fn a_recording_that_ended_by_itself_is_replaced() {
        let mut slot: Slot<&str> = Slot::new();
        let t = slot.begin(|_| false).unwrap();
        slot.opened(t, "rec").unwrap();
        assert!(slot.begin(|_| true).is_some());
        assert_eq!(slot.take(), None, "the ended recording was dropped");
    }
}
