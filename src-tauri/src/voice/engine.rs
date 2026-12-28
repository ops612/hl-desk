//! Speech to text with transcribe.cpp (transcribe-cpp, MIT; the engine of the open-source app
//! Handy). Windows: one CPU library per processor generation ships next to the app and the engine
//! loads the best one the PC can run, down to SSE4.2. macOS: Metal on Apple silicon, CPU on Intel.
//! The model stays loaded for a few minutes after use, so the next sentence starts at once.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use transcribe_cpp::{Backend, KvType, Model, ModelOptions, RunOptions, SessionOptions, VadOptions};

use crate::applog;

/// The model is dropped after this long without use (it holds several hundred MB).
const KEEP_LOADED: Duration = Duration::from_secs(300);
/// Kept before the first and after the last speech (samples at 16 kHz, 0.3 s).
const PAD: usize = 4_800;

struct Loaded {
    path: PathBuf,
    model: Model,
    used: Instant,
}

/// One load or transcription at a time; the lock is held through both.
static LOADED: Mutex<Option<Loaded>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<Loaded>> {
    LOADED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Registers the engine's compute devices, once (the native registry is not safe to race).
pub fn init() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let result = transcribe_cpp::init_backends_default().map_err(|e| format!("the voice engine could not start: {e}"));
        match &result {
            Ok(()) => applog::info(&format!("voice: engine ready, {} device(s)", transcribe_cpp::device_count())),
            Err(e) => applog::error(&format!("voice: {e}")),
        }
        result
    })
    .clone()
}

/// Processor threads: the physical cores, at most 4. More (hyper-threads, or every logical core)
/// made the engine's spinning workers wait on each other on a 4-core / 8-thread i7-3630QM.
/// Without a physical count: half the logical cores.
fn threads_for(physical: Option<usize>, logical: usize) -> usize {
    physical.unwrap_or(logical / 2).clamp(1, 4).min(logical.max(1))
}

/// The number of physical processor cores (Windows), or None.
#[cfg(windows)]
fn physical_cores() -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{
        GetLogicalProcessorInformation, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION,
    };
    let size = std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
    let mut len: u32 = 0;
    // SAFETY: a null buffer asks for the needed length in bytes.
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf: Vec<SYSTEM_LOGICAL_PROCESSOR_INFORMATION> = Vec::with_capacity(len as usize / size + 1);
    // SAFETY: buf has room for `len` bytes; the call writes at most that many and sets len.
    let ok = unsafe { GetLogicalProcessorInformation(buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return None;
    }
    // SAFETY: the call filled len / size entries.
    unsafe { buf.set_len((len as usize / size).min(buf.capacity())) };
    let cores = buf.iter().filter(|i| i.Relationship == RelationProcessorCore).count();
    (cores > 0).then_some(cores)
}

/// Apple silicon has no hyper-threads: every logical core is a physical one.
#[cfg(not(windows))]
fn physical_cores() -> Option<usize> {
    if cfg!(target_arch = "aarch64") {
        std::thread::available_parallelism().ok().map(|n| n.get())
    } else {
        None
    }
}

pub fn thread_count() -> usize {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    threads_for(physical_cores(), logical)
}

fn model(slot: &mut Option<Loaded>, path: &Path) -> Result<Model, String> {
    if let Some(loaded) = slot.as_mut().filter(|l| l.path == path) {
        loaded.used = Instant::now();
        return Ok(loaded.model.clone());
    }
    init()?;
    let t = Instant::now();
    let model = Model::load(path).map_err(|e| format!("could not load the voice model: {e}"))?;
    applog::info(&format!("voice: model loaded in {} ms on {}", t.elapsed().as_millis(), model.backend()));
    *slot = Some(Loaded { path: path.to_path_buf(), model: model.clone(), used: Instant::now() });
    std::thread::spawn(unload_when_idle);
    Ok(model)
}

/// One of these runs while a model is loaded.
fn unload_when_idle() {
    loop {
        let idle = match lock().as_ref() {
            Some(loaded) => loaded.used.elapsed(),
            None => return,
        };
        if idle < KEEP_LOADED {
            std::thread::sleep(KEEP_LOADED - idle);
            continue;
        }
        let mut slot = lock();
        if slot.as_ref().is_some_and(|l| l.used.elapsed() >= KEEP_LOADED) {
            *slot = None;
            applog::info("voice: model unloaded");
            return;
        }
    }
}

/// Loads the model while the person is still speaking, so the wait after is shorter.
pub fn preload(path: &Path) {
    if let Err(e) = model(&mut lock(), path) {
        applog::error(&format!("voice: preload: {e}"));
    }
}

/// Where the speech is, from the silence detector (Silero VAD), or None when nobody spoke. Speech
/// models invent words for silence and noise, so those never reach the model.
fn speech(vad: &Path, pcm: &[f32]) -> Result<Option<std::ops::Range<usize>>, String> {
    init()?;
    let options = ModelOptions { backend: Backend::Cpu, ..Default::default() };
    let model = Model::load_with(vad, &options).map_err(|e| e.to_string())?;
    let mut session = model.vad_session().map_err(|e| e.to_string())?;
    let options = VadOptions { threshold: 0.4, min_speech_ms: 150, ..Default::default() };
    let found = session.run(pcm, &options).map_err(|e| e.to_string())?.segments;
    let (Some(first), Some(last)) = (found.first(), found.last()) else { return Ok(None) };
    let start = (first.start_sample.max(0) as usize).saturating_sub(PAD);
    let end = (last.end_sample.max(0) as usize).saturating_add(PAD).min(pcm.len());
    Ok((start < end).then_some(start..end))
}

pub struct Heard {
    /// Empty when nobody spoke.
    pub text: String,
    /// The language chosen, or the one the model detected.
    pub language: Option<String>,
}

/// Writes down 16 kHz mono samples. `language`: a code from text::LANGUAGES, or None to detect.
pub fn transcribe(path: &Path, vad: &Path, pcm: &[f32], language: Option<&str>) -> Result<Heard, String> {
    let range = speech(vad, pcm).unwrap_or_else(|e| {
        applog::error(&format!("voice: silence check: {e}"));
        Some(0..pcm.len())
    });
    let Some(range) = range else {
        applog::info("voice: no speech in the recording");
        return Ok(Heard { text: String::new(), language: None });
    };
    let mut slot = lock();
    let model = model(&mut slot, path)?;
    let threads = thread_count();
    let t = Instant::now();
    // Windows runs on the processor: full precision there saves converting back and forth, which
    // took a third of the time on an i7-3630QM. macOS keeps the engine's choice for Metal.
    let kv_type = if cfg!(windows) { KvType::F32 } else { KvType::Auto };
    let mut session = model
        .session_with(&SessionOptions { n_threads: threads as i32, kv_type, ..Default::default() })
        .map_err(|e| format!("could not start the voice model: {e}"))?;
    let options = RunOptions { language: language.map(str::to_string), ..Default::default() };
    let speech_ms = range.len() / 16;
    let out = session.run(&pcm[range], &options).map_err(|e| format!("voice to text failed: {e}"))?;
    if let Some(loaded) = slot.as_mut() {
        loaded.used = Instant::now();
    }
    let language = language.map(str::to_string).or(out.language);
    applog::info(&format!(
        "voice: wrote down {speech_ms} ms of speech in {} ms ({threads} threads, language {})",
        t.elapsed().as_millis(),
        language.as_deref().unwrap_or("unknown")
    ));
    Ok(Heard { text: out.text.trim().to_string(), language })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_are_physical_cores_up_to_4() {
        assert_eq!(threads_for(Some(4), 8), 4, "i7-3630QM: 4 cores, 8 threads");
        assert_eq!(threads_for(Some(8), 16), 4);
        assert_eq!(threads_for(Some(2), 4), 2);
        assert_eq!(threads_for(None, 8), 4);
        assert_eq!(threads_for(None, 4), 2);
        assert_eq!(threads_for(None, 1), 1);
        assert_eq!(threads_for(Some(0), 2), 1);
        assert!((1..=4).contains(&thread_count()));
    }

    fn read_wav(name: &str) -> Vec<f32> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
        let mut reader = hound::WavReader::open(&path).expect("open wav");
        let spec = reader.spec();
        assert_eq!((spec.sample_rate, spec.channels, spec.bits_per_sample), (16_000, 1, 16), "{name}");
        reader.samples::<i16>().map(|s| s.expect("wav sample") as f32 / 32768.0).collect()
    }

    fn vad() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join(crate::voice::VAD_FILE)
    }

    #[test]
    fn finds_speech_and_ignores_silence_and_noise() {
        assert_eq!(speech(&vad(), &vec![0.0; 32_000]).expect("silence"), None);
        // A steady hum with some hiss, as from a fan.
        let mut seed = 1u32;
        let hum: Vec<f32> = (0..48_000)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (i as f32 * 100.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.05 + (seed >> 16) as f32 / 65_536.0 * 0.02
            })
            .collect();
        assert_eq!(speech(&vad(), &hum).expect("hum"), None);
        let mut clip = vec![0.0; 32_000];
        clip.extend(read_wav("voice-en.wav"));
        clip.extend(vec![0.0; 32_000]);
        let range = speech(&vad(), &clip).expect("speech").expect("speech found");
        assert!(range.start > 20_000 && range.end < clip.len() - 16_000, "{range:?} of {}", clip.len());
    }

    /// The real model on real recordings. Runs where HL_VOICE_MODELS points at a folder with the
    /// model (CI downloads it); elsewhere it prints a skip line. Fixtures: see tests/fixtures/README.md.
    #[test]
    fn writes_down_english_and_cantonese() {
        let Some(dir) = std::env::var_os("HL_VOICE_MODELS").map(PathBuf::from) else {
            eprintln!("voice: HL_VOICE_MODELS not set, skipping");
            return;
        };
        let model = dir.join(crate::voice::MODEL.name);
        assert!(model.exists(), "HL_VOICE_MODELS is set but {} is missing", model.display());
        for (clip, language, want) in [
            ("voice-en.wav", Some("en"), "supplier"),
            ("voice-en.wav", None, "supplier"),
            ("voice-yue.wav", Some("yue"), "你會經歷永夜"),
            ("voice-yue.wav", None, "你會經歷永夜"),
        ] {
            let pcm = read_wav(clip);
            let t = Instant::now();
            let heard = transcribe(&model, &vad(), &pcm, language).expect("transcribe");
            let text = crate::voice::text::finish(&heard.text, heard.language.as_deref(), "traditional");
            eprintln!(
                "voice: RESULT {clip} language={language:?} detected={:?} audio_ms={} ms={} text={text:?}",
                heard.language,
                pcm.len() / 16,
                t.elapsed().as_millis()
            );
            assert!(text.to_lowercase().contains(want), "{clip}: {text}");
        }
    }
}
