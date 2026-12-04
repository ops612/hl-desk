//! Videos for the Compress window: a smaller MP4 (H.264 + AAC) with what the system already has.
//! - macOS: /usr/bin/avconvert (AVFoundation's export presets), no download.
//! - Windows: Media Foundation's source reader (decodes and scales) and sink writer (encodes).
//! Levels: "large" (longest side 1920 px), "medium" (1280 px), "small" (960 px); never enlarged.

use std::path::Path;

/// Longest side, video bits per second and audio bytes per second for a level.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn settings(level: &str) -> (u32, u32, u32) {
    match level {
        "large" => (1920, 6_000_000, 24_000),
        "medium" => (1280, 2_500_000, 16_000),
        _ => (960, 1_200_000, 12_000),
    }
}

/// The frame size for a video of `width` x `height` whose longest side may be at most `max`:
/// aspect kept, never enlarged, both even (the H.264 encoder needs that), at least 2.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn frame_size(width: u32, height: u32, max: u32) -> (u32, u32) {
    let long = width.max(height).max(1);
    let (w, h) = if long <= max {
        (width, height)
    } else {
        let scale = |v: u32| ((v as u64 * max as u64 + long as u64 / 2) / long as u64) as u32;
        (scale(width), scale(height))
    };
    let even = |v: u32| (v & !1).max(2);
    (even(w), even(h))
}

#[cfg(target_os = "macos")]
pub fn compress(input: &Path, output: &Path, level: &str) -> Result<(), String> {
    let preset = match level {
        "large" => "Preset1920x1080",
        "medium" => "Preset1280x720",
        _ => "Preset960x540",
    };
    let out = std::process::Command::new("/usr/bin/avconvert")
        .arg("--source")
        .arg(input)
        .arg("--output")
        .arg(output)
        .args(["--preset", preset, "--replace"])
        .output()
        .map_err(|e| format!("avconvert could not start: {e}"))?;
    if out.status.success() && output.exists() {
        Ok(())
    } else {
        let _ = std::fs::remove_file(output);
        Err(format!(
            "avconvert failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(windows)]
pub fn compress(input: &Path, output: &Path, level: &str) -> Result<(), String> {
    let result = win::compress(input, output, level).map_err(|e| e.to_string());
    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }
    result
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn compress(_input: &Path, _output: &Path, _level: &str) -> Result<(), String> {
    Err("Videos are not supported on this system".into())
}

#[cfg(windows)]
mod win {
    use std::path::Path;

    use windows::{
        core::{Result, GUID, HSTRING},
        Win32::{
            Media::MediaFoundation::*,
            System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED},
        },
    };

    use super::{frame_size, settings};
    use crate::applog;

    /// MF_VERSION (MF_SDK_VERSION 0x0002 << 16 | MF_API_VERSION 0x0070).
    const MF_VERSION_VALUE: u32 = 0x0002_0070;
    const MF_SOURCE_READER_ANY_STREAM_VALUE: u32 = 0xFFFF_FFFE;
    const READERF_ERROR: u32 = 0x1;
    const READERF_ENDOFSTREAM: u32 = 0x2;
    const READERF_STREAMTICK: u32 = 0x100;

    fn pack(hi: u32, lo: u32) -> u64 {
        ((hi as u64) << 32) | lo as u64
    }

    fn unpack(v: u64) -> (u32, u32) {
        ((v >> 32) as u32, v as u32)
    }

    fn attributes(count: u32) -> Result<IMFAttributes> {
        let mut attrs: Option<IMFAttributes> = None;
        unsafe { MFCreateAttributes(&mut attrs, count)? };
        attrs.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
    }

    /// Starts COM (this thread) and Media Foundation; undone on drop.
    struct Started {
        com: bool,
    }

    impl Started {
        fn new() -> Result<Self> {
            // SAFETY: COM and Media Foundation start-up on this thread; balanced in Drop.
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            if let Err(e) = unsafe { MFStartup(MF_VERSION_VALUE, 0) } {
                if com {
                    unsafe { CoUninitialize() };
                }
                return Err(e);
            }
            Ok(Started { com })
        }
    }

    impl Drop for Started {
        fn drop(&mut self) {
            // SAFETY: matches the successful MFStartup / CoInitializeEx in new().
            unsafe {
                let _ = MFShutdown();
                if self.com {
                    CoUninitialize();
                }
            }
        }
    }

    /// The first video and the first audio stream of the file (real stream numbers); every
    /// other stream is turned off so the reader does not decode it.
    unsafe fn pick_streams(reader: &IMFSourceReader) -> (Option<u32>, Option<u32>) {
        let (mut video, mut audio) = (None, None);
        let mut i = 0u32;
        while let Ok(t) = reader.GetNativeMediaType(i, 0) {
            let major = t.GetGUID(&MF_MT_MAJOR_TYPE).unwrap_or(GUID::zeroed());
            let keep = if major == MFMediaType_Video && video.is_none() {
                video = Some(i);
                true
            } else if major == MFMediaType_Audio && audio.is_none() {
                audio = Some(i);
                true
            } else {
                false
            };
            let _ = reader.SetStreamSelection(i, keep.into());
            i += 1;
            if i > 64 {
                break;
            }
        }
        (video, audio)
    }

    pub fn compress(input: &Path, output: &Path, level: &str) -> Result<()> {
        let _started = Started::new()?;
        let (max, bitrate, audio_bytes) = settings(level);
        unsafe {
            let reader_attrs = attributes(1)?;
            reader_attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            let reader =
                MFCreateSourceReaderFromURL(&HSTRING::from(input.as_os_str()), &reader_attrs)?;
            let (video, audio) = pick_streams(&reader);
            let Some(video) = video else {
                return Err(windows::core::Error::new(
                    windows::Win32::Foundation::E_INVALIDARG,
                    "no video stream",
                ));
            };

            // Video: decoded and scaled by the reader to NV12 at the new size.
            let native = reader.GetNativeMediaType(video, 0)?;
            let (src_w, src_h) = unpack(native.GetUINT64(&MF_MT_FRAME_SIZE)?);
            let rate = native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(pack(30, 1));
            let rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
            let (w, h) = frame_size(src_w, src_h, max);
            applog::info(&format!(
                "compress video: {src_w}x{src_h} -> {w}x{h}, rotation {rotation}, {bitrate} bps"
            ));
            let raw = MFCreateMediaType()?;
            raw.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            raw.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            raw.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            raw.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
            raw.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            raw.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            reader.SetCurrentMediaType(video, None, &raw)?;
            let raw = reader.GetCurrentMediaType(video)?;

            let writer_attrs = attributes(2)?;
            writer_attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            writer_attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            let writer = MFCreateSinkWriterFromURL(
                &HSTRING::from(output.as_os_str()),
                None::<&IMFByteStream>,
                &writer_attrs,
            )?;
            let no_params = attributes(1)?;

            let h264 = MFCreateMediaType()?;
            h264.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            h264.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            h264.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            h264.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            h264.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
            h264.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            h264.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            if rotation != 0 {
                // Phone videos are stored sideways with a rotation flag: keep the flag.
                h264.SetUINT32(&MF_MT_VIDEO_ROTATION, rotation)?;
            }
            let video_out = writer.AddStream(&h264)?;
            writer.SetInputMediaType(video_out, &raw, &no_params)?;

            // Audio: decoded to 16-bit PCM (stereo, 44.1 or 48 kHz), encoded to AAC.
            let mut audio_map: Option<(u32, u32)> = None;
            if let Some(audio) = audio {
                match add_audio(&reader, &writer, &no_params, audio, audio_bytes) {
                    Ok(out) => audio_map = Some((audio, out)),
                    Err(e) => {
                        // A video whose sound cannot be converted keeps no sound rather than
                        // failing; the log says so.
                        applog::warn(&format!("compress video: sound left out ({e})"));
                        let _ = reader.SetStreamSelection(audio, false.into());
                    }
                }
            }

            writer.BeginWriting()?;
            let mut video_done = false;
            let mut audio_done = audio_map.is_none();
            while !(video_done && audio_done) {
                let mut stream = 0u32;
                let mut flags = 0u32;
                let mut time = 0i64;
                let mut sample: Option<IMFSample> = None;
                reader.ReadSample(
                    MF_SOURCE_READER_ANY_STREAM_VALUE,
                    0,
                    Some(&mut stream as *mut u32),
                    Some(&mut flags as *mut u32),
                    Some(&mut time as *mut i64),
                    Some(&mut sample as *mut Option<IMFSample>),
                )?;
                if flags & READERF_ERROR != 0 {
                    return Err(windows::core::Error::new(
                        windows::Win32::Foundation::E_FAIL,
                        "the video could not be read",
                    ));
                }
                let out = if stream == video {
                    Some(video_out)
                } else {
                    audio_map.filter(|(a, _)| *a == stream).map(|(_, o)| o)
                };
                let Some(out) = out else { continue };
                if let Some(sample) = sample {
                    writer.WriteSample(out, &sample)?;
                }
                if flags & READERF_STREAMTICK != 0 {
                    writer.SendStreamTick(out, time)?;
                }
                if flags & READERF_ENDOFSTREAM != 0 {
                    if stream == video {
                        video_done = true;
                    } else {
                        audio_done = true;
                    }
                }
            }
            writer.Finalize()?;
        }
        Ok(())
    }

    unsafe fn add_audio(
        reader: &IMFSourceReader,
        writer: &IMFSinkWriter,
        no_params: &IMFAttributes,
        audio: u32,
        audio_bytes: u32,
    ) -> Result<u32> {
        let native = reader.GetNativeMediaType(audio, 0)?;
        let src_rate = native.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(48_000);
        // The AAC encoder takes 44.1 or 48 kHz only.
        let rate = if src_rate == 44_100 { 44_100 } else { 48_000 };
        let pcm = MFCreateMediaType()?;
        pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        reader.SetCurrentMediaType(audio, None, &pcm)?;
        let pcm = reader.GetCurrentMediaType(audio)?;
        let channels = pcm.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
        let rate = pcm.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;

        let aac = MFCreateMediaType()?;
        aac.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        aac.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        aac.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        aac.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        aac.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, audio_bytes)?;
        let out = writer.AddStream(&aac)?;
        writer.SetInputMediaType(out, &pcm, no_params)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_sizes_are_even_and_never_enlarged() {
        assert_eq!(frame_size(3840, 2160, 1280), (1280, 720));
        assert_eq!(frame_size(1080, 1920, 960), (540, 960));
        assert_eq!(frame_size(640, 360, 1920), (640, 360));
        assert_eq!(frame_size(641, 359, 1920), (640, 358));
        assert_eq!(frame_size(1920, 817, 1280), (1280, 544));
    }

    #[test]
    fn levels() {
        assert_eq!(settings("large").0, 1920);
        assert_eq!(settings("medium").0, 1280);
        assert_eq!(settings("small").0, 960);
    }
}
