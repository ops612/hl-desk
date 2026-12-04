//! Compress window (label "compress"): staff drop or choose photos, videos or PDFs and get
//! smaller copies to send. Front end: compress.html, src/compress/. Capability: compress.json.
//!
//! Opened with the main window's Compress button (compress_open). A copy is saved next to the
//! original as "<name> (small).<ext>"; when it is not smaller than the original it is deleted
//! and the row says so. The original is never changed.
//! - Photos: read (EXIF rotation applied, transparency on white), scaled, saved as JPEG.
//! - Videos (compress/video.rs): a smaller MP4 with the system's own encoders.
//! - PDFs (compress/pdf.rs): the pictures inside scaled and saved again as JPEG.

mod pdf;
mod video;

use std::path::{Path, PathBuf};

use image::{
    codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, ImageDecoder, ImageReader,
    RgbImage,
};
use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::applog;

const LABEL: &str = "compress";

/// Picture types it reads (lower case). Others get "not a picture HL Desk can read".
/// GIFs are left alone: a JPEG would keep only the first frame of an animation.
const IMAGE_TYPES: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff"];
/// Video types the system can usually read (MP4/MOV everywhere; the others on Windows).
const VIDEO_TYPES: &[&str] = &["mp4", "mov", "m4v", "avi", "wmv", "3gp"];
/// Levels: "large", "medium", "small".
const LEVELS: &[&str] = &["large", "medium", "small"];

/// Longest side and JPEG quality for a level: "large" (every pixel kept, 85), "medium"
/// (2560 px, 80) or "small" (1600 px, 70).
fn level(name: &str) -> Option<(u32, u8)> {
    match name {
        "large" => Some((u32::MAX, 85)),
        "medium" => Some((2560, 80)),
        "small" => Some((1600, 70)),
        _ => None,
    }
}

/// The size an image is scaled to so its longest side is at most `max` (never enlarged).
fn fit(width: u32, height: u32, max: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= max {
        return (width, height);
    }
    let scale = |v: u32| ((v as u64 * max as u64 + long as u64 / 2) / long as u64).max(1) as u32;
    (scale(width), scale(height))
}

/// "<dir>/<stem> (small).<ext>", or "(small 2)", "(small 3)"... when that name is taken.
fn output_path(input: &Path, ext: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let dir = input.parent().unwrap_or(Path::new(""));
    let stem = input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem} (small).{ext}") } else { format!("{stem} (small {n}).{ext}") };
        let path = dir.join(name);
        if !exists(&path) {
            return path;
        }
        n += 1;
    }
}

/// A result of this window: "<stem> (small)" or "<stem> (small N)".
fn is_small_copy(path: &Path) -> bool {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let Some(open) = stem.rfind(" (small") else { return false };
    let rest = &stem[open + " (small".len()..];
    rest == ")" || rest.strip_prefix(' ').and_then(|r| r.strip_suffix(')')).is_some_and(|n| n.parse::<u32>().is_ok())
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// One file's result, shown as a row.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Done {
    input: String,
    /// The smaller copy; None when nothing was written (see `note`).
    output: Option<String>,
    before: u64,
    after: u64,
    /// Why there is no copy, in words for staff.
    note: Option<String>,
}

/// Puts transparent pixels on white (JPEG has no transparency).
fn on_white(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let rgba = image.into_rgba8();
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
        let a = p[3] as u32;
        for c in 0..3 {
            o[c] = ((p[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

fn compress_image(input: &Path, output: &Path, level: &str) -> Result<(), String> {
    let (max, quality) = self::level(level).ok_or("unknown level")?;
    let mut decoder = ImageReader::open(input)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_decoder()
        .map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    let (w, h) = fit(image.width(), image.height(), max);
    if (w, h) != (image.width(), image.height()) {
        image = image.resize_exact(w, h, FilterType::Triangle);
    }
    let rgb = on_white(image);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    std::fs::write(output, &jpeg).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Photo,
    Video,
    Pdf,
}

fn compress_one(path: &str, level: &str) -> Done {
    let input = Path::new(path);
    let before = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    let done = |output: Option<String>, after: u64, note: Option<&str>| Done {
        input: path.to_string(),
        output,
        before,
        after,
        note: note.map(str::to_string),
    };
    let ext = extension(input);
    if ext == "gif" {
        return done(None, 0, Some("GIFs are kept as they are (they may move)."));
    }
    if is_small_copy(input) {
        return done(None, 0, Some("Already a small copy."));
    }
    let kind = if IMAGE_TYPES.contains(&ext.as_str()) {
        Kind::Photo
    } else if VIDEO_TYPES.contains(&ext.as_str()) {
        Kind::Video
    } else if ext == "pdf" {
        Kind::Pdf
    } else {
        return done(None, 0, Some("HL Desk compresses photos, videos and PDFs only."));
    };
    let out_ext = match kind {
        Kind::Photo => "jpg",
        Kind::Video => "mp4",
        Kind::Pdf => "pdf",
    };
    let output = output_path(input, out_ext, |p| p.exists());
    let started = std::time::Instant::now();
    let result = match kind {
        Kind::Photo => compress_image(input, &output, level),
        Kind::Video => video::compress(input, &output, level),
        Kind::Pdf => pdf::compress(input, &output, level).map(|n| {
            applog::info(&format!("compress: {path}: {n} picture(s) redone"));
        }),
    };
    let after = std::fs::metadata(&output).map(|m| m.len()).ok();
    match (result, after) {
        (Ok(()), Some(after)) if after < before => {
            applog::info(&format!(
                "compress: {path} {before} -> {after} bytes in {} ms",
                started.elapsed().as_millis()
            ));
            done(Some(output.to_string_lossy().to_string()), after, None)
        }
        (Ok(()), _) => {
            let _ = std::fs::remove_file(&output);
            applog::info(&format!("compress: {path} already small ({before} bytes)"));
            let note = match kind {
                Kind::Pdf => "Already small: no pictures inside to shrink.",
                _ => "Already small, nothing to save.",
            };
            done(None, before, Some(note))
        }
        (Err(e), _) => {
            let _ = std::fs::remove_file(&output);
            applog::error(&format!("compress: {path} failed: {e}"));
            let note = match kind {
                Kind::Photo => "Could not read this picture.",
                Kind::Video => "Could not convert this video.",
                Kind::Pdf if e == "password-protected" => "Password-protected PDFs can't be compressed.",
                Kind::Pdf => "Could not read this PDF.",
            };
            done(None, 0, Some(note))
        }
    }
}

/// Compresses each file at `level` ("large", "medium" or "small"), off the main thread.
#[tauri::command]
async fn compress_files(paths: Vec<String>, level: String) -> Result<Vec<Done>, String> {
    if !LEVELS.contains(&level.as_str()) {
        return Err(format!("unknown level {level}"));
    }
    tauri::async_runtime::spawn_blocking(move || {
        paths.iter().map(|p| compress_one(p, &level)).collect()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Test hook (no window): `hl-desk.exe --compress-test <level> <file>...` compresses each file
/// and writes one line per file to <temp>/hl-desk-compress-test.txt, then the app exits.
pub fn cli_test(args: &[String]) -> bool {
    let Some(at) = args.iter().position(|a| a == "--compress-test") else { return false };
    let level = args.get(at + 1).cloned().unwrap_or_else(|| "medium".into());
    let mut lines = Vec::new();
    for path in args.iter().skip(at + 2) {
        let d = compress_one(path, &level);
        lines.push(format!(
            "{} | {} -> {} | {} | {}",
            d.input,
            d.before,
            d.after,
            d.output.unwrap_or_default(),
            d.note.unwrap_or_default()
        ));
    }
    let _ = std::fs::write(std::env::temp_dir().join("hl-desk-compress-test.txt"), lines.join("\n"));
    true
}

/// Puts a file on the clipboard as a file (pastes into a chat or email as an attachment).
#[tauri::command]
fn compress_copy(app: AppHandle, path: String) -> Result<(), String> {
    crate::clipboard::copy_paths(&app, &[path])
}

/// Shows a file selected in Finder / File Explorer.
#[tauri::command]
fn compress_reveal(path: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let opened = std::process::Command::new("open").arg("-R").arg(&path).spawn();
    // raw_arg: explorer.exe does not understand Rust's quoting of the whole "/select,<path>"
    // argument and opens a default folder when the path has a space.
    #[cfg(target_os = "windows")]
    let opened = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn()
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let opened = std::process::Command::new("xdg-open")
        .arg(Path::new(&path).parent().unwrap_or(Path::new(".")))
        .spawn();
    opened.map(|_| ()).map_err(|e| e.to_string())
}

/// Opens the window off the main thread (building a web view window on it can deadlock on
/// Windows), or shows and focuses it when it exists.
fn open_soon(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
            return;
        }
        let built = WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App("compress.html".into()))
            .title("HL Desk Compress")
            .inner_size(380.0, 480.0)
            .min_inner_size(320.0, 360.0)
            .center()
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(true)
            .build();
        match built {
            Ok(window) => {
                let _ = window.set_focus();
                applog::info("compress: window created");
            }
            Err(e) => applog::error(&format!("compress: could not create the window: {e}")),
        }
    });
}

/// The main window's Compress button.
#[tauri::command]
fn compress_open(app: AppHandle) {
    open_soon(&app);
}

pub fn commands() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![compress_open, compress_files, compress_copy, compress_reveal]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(level("large"), Some((u32::MAX, 85)));
        assert_eq!(level("medium"), Some((2560, 80)));
        assert_eq!(level("small"), Some((1600, 70)));
        assert_eq!(level("huge"), None);
    }

    #[test]
    fn fit_keeps_aspect_and_never_enlarges() {
        assert_eq!(fit(800, 600, 1600), (800, 600));
        assert_eq!(fit(9000, 6000, u32::MAX), (9000, 6000));
        assert_eq!(fit(4032, 3024, 1600), (1600, 1200));
        assert_eq!(fit(3024, 4032, 2560), (1920, 2560));
    }

    #[test]
    fn output_names_do_not_overwrite() {
        let input = Path::new("photos").join("IMG_1.HEIC.png");
        let taken = [Path::new("photos").join("IMG_1.HEIC (small).jpg")];
        assert_eq!(output_path(&input, "jpg", |_| false), Path::new("photos").join("IMG_1.HEIC (small).jpg"));
        assert_eq!(
            output_path(&input, "jpg", |p| taken.iter().any(|t| t == p)),
            Path::new("photos").join("IMG_1.HEIC (small 2).jpg")
        );
    }

    #[test]
    fn small_copies_are_recognised() {
        assert!(is_small_copy(Path::new("a (small).jpg")));
        assert!(is_small_copy(Path::new("a b (small 12).jpg")));
        assert!(!is_small_copy(Path::new("a (smaller).jpg")));
        assert!(!is_small_copy(Path::new("IMG_1.jpg")));
    }

    #[test]
    fn transparent_pixels_go_white() {
        let mut rgba = image::RgbaImage::new(2, 1);
        rgba.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        rgba.put_pixel(1, 0, image::Rgba([10, 20, 30, 255]));
        let rgb = on_white(DynamicImage::ImageRgba8(rgba));
        assert_eq!(rgb.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(rgb.get_pixel(1, 0).0, [10, 20, 30]);
    }

    #[test]
    fn compresses_a_big_png_and_skips_other_files() {
        let dir = std::env::temp_dir().join(format!("hl-compress-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("shot.png");
        // Noise, like a photo: PNG cannot shrink it much, JPEG can.
        let mut seed: u32 = 1;
        let img = image::RgbImage::from_fn(3000, 2000, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let [r, g, b, _] = seed.to_le_bytes();
            image::Rgb([r, g, b])
        });
        img.save(&input).unwrap();
        let done = compress_one(input.to_str().unwrap(), "small");
        let out = PathBuf::from(done.output.expect("a smaller copy"));
        assert!(done.after < done.before);
        let back = image::open(&out).unwrap();
        assert_eq!((back.width(), back.height()), (1600, 1067));
        assert!(input.exists());
        let other = compress_one(dir.join("notes.docx").to_str().unwrap(), "small");
        assert!(other.output.is_none() && other.note.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
