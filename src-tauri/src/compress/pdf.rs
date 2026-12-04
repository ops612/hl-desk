//! PDFs for the Compress window: the pictures inside are scaled down and saved again as JPEG;
//! text, vector drawings and fonts are kept as they are. Only pictures that can be redone
//! safely are touched: 8-bit RGB or grey (also through an RGB or grey ICC profile), stored as
//! JPEG or as plain compressed pixels, with no colour-key mask. CMYK pictures (print files),
//! JPEG 2000 and the like are left alone. A picture is replaced only when the new one is smaller.

use std::path::Path;

use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, GrayImage, RgbImage};
use lopdf::{Document, Object, ObjectId, Stream};

/// Longest side and JPEG quality of the pictures for a level.
pub fn settings(level: &str) -> (u32, u8) {
    match level {
        "large" => (3000, 85),
        "medium" => (2000, 78),
        _ => (1400, 68),
    }
}

/// Number of colour components (1 grey, 3 RGB) of a colour space we can redo, else None.
fn components(doc: &Document, cs: &Object) -> Option<u8> {
    match cs {
        Object::Name(n) if n == b"DeviceRGB" => Some(3),
        Object::Name(n) if n == b"DeviceGray" => Some(1),
        Object::Reference(id) => components(doc, doc.get_object(*id).ok()?),
        Object::Array(a) if a.len() == 2 && a[0].as_name().ok() == Some(b"ICCBased".as_slice()) => {
            let stream = match &a[1] {
                Object::Reference(id) => doc.get_object(*id).ok()?.as_stream().ok()?,
                other => other.as_stream().ok()?,
            };
            match stream.dict.get(b"N").ok()?.as_i64().ok()? {
                3 => Some(3),
                1 => Some(1),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The only filter of a stream, if it has exactly one (or none: Some(None)).
fn single_filter(dict: &lopdf::Dictionary) -> Option<Option<Vec<u8>>> {
    match dict.get(b"Filter") {
        Err(_) => Some(None),
        Ok(Object::Name(n)) => Some(Some(n.clone())),
        Ok(Object::Array(a)) if a.len() == 1 => Some(Some(a[0].as_name().ok()?.to_vec())),
        Ok(Object::Array(a)) if a.is_empty() => Some(None),
        _ => None,
    }
}

/// Undoes PNG row filters: each row is one filter byte (0 None, 1 Sub, 2 Up, 3 Average,
/// 4 Paeth) and `row` bytes; `bpp` bytes per pixel. None when the data is cut short or bad.
fn unpredict_png(data: &[u8], row: usize, bpp: usize) -> Option<Vec<u8>> {
    let rows = data.len() / (row + 1);
    let mut out = vec![0u8; rows * row];
    for r in 0..rows {
        let filter = data[r * (row + 1)];
        let src = &data[r * (row + 1) + 1..(r + 1) * (row + 1)];
        let (done, cur) = out.split_at_mut(r * row);
        let prev = if r == 0 { None } else { Some(&done[(r - 1) * row..]) };
        let cur = &mut cur[..row];
        for i in 0..row {
            let a = if i >= bpp { cur[i - bpp] as i16 } else { 0 };
            let b = prev.map_or(0, |p| p[i] as i16);
            let c = if i >= bpp { prev.map_or(0, |p| p[i - bpp] as i16) } else { 0 };
            let add = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => return None,
            };
            cur[i] = src[i].wrapping_add(add as u8);
        }
    }
    Some(out)
}

/// What a picture becomes: new JPEG bytes, size and colour space name.
struct Redone {
    jpeg: Vec<u8>,
    width: u32,
    height: u32,
    gray: bool,
    /// The soft mask's id and its new grey pixels (same size as the picture).
    mask: Option<(ObjectId, Vec<u8>)>,
}

/// The pixels of a picture stream: `n` colour components (1 or 3), 8 bits each.
fn pixels(doc: &Document, stream: &Stream, width: u32, height: u32, n: u8) -> Option<DynamicImage> {
    let dict = &stream.dict;
    let image = match single_filter(dict)?.as_deref() {
        Some(b"DCTDecode") => {
            let img = image::load_from_memory_with_format(&stream.content, image::ImageFormat::Jpeg).ok()?;
            if (img.width(), img.height()) != (width, height) {
                return None;
            }
            img
        }
        Some(b"FlateDecode") | None => {
            let mut raw = stream.decompressed_content().ok()?;
            if let Ok(parms) = dict.get(b"DecodeParms") {
                let parms = match parms {
                    Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok()?,
                    other => other.as_dict().ok()?,
                };
                let get = |k: &[u8], default: i64| parms.get(k).and_then(|o| o.as_i64()).unwrap_or(default);
                let predictor = get(b"Predictor", 1);
                if predictor >= 10 {
                    // PNG row filters: only the plain case (8 bits, our colours, one row per line).
                    if get(b"Colors", 1) != n as i64
                        || get(b"BitsPerComponent", 8) != 8
                        || get(b"Columns", 1) != width as i64
                    {
                        return None;
                    }
                    // Some readers undo the row filters already: only undo them while the
                    // filter bytes are still there (one extra byte per row).
                    let row = width as usize * n as usize;
                    if raw.len() == height as usize * (row + 1) {
                        raw = unpredict_png(&raw, row, n as usize)?;
                    }
                } else if predictor != 1 {
                    return None; // TIFF predictor: left alone
                }
            }
            if raw.len() < (width as usize) * (height as usize) * n as usize {
                return None;
            }
            raw.truncate((width as usize) * (height as usize) * n as usize);
            match n {
                3 => DynamicImage::ImageRgb8(RgbImage::from_raw(width, height, raw)?),
                _ => DynamicImage::ImageLuma8(GrayImage::from_raw(width, height, raw)?),
            }
        }
        _ => return None,
    };
    Some(image)
}

/// Width and height of a picture stream.
fn size_of(dict: &lopdf::Dictionary) -> Option<(u32, u32)> {
    let width = u32::try_from(dict.get(b"Width").ok()?.as_i64().ok()?).ok()?;
    let height = u32::try_from(dict.get(b"Height").ok()?.as_i64().ok()?).ok()?;
    Some((width, height))
}

/// The soft mask (transparency) a picture points to, if any.
fn smask_id(dict: &lopdf::Dictionary) -> Option<ObjectId> {
    match dict.get(b"SMask") {
        Ok(Object::Reference(id)) => Some(*id),
        _ => None,
    }
}

fn redo(doc: &Document, id: ObjectId, max: u32, quality: u8) -> Option<Redone> {
    let stream = doc.get_object(id).ok()?.as_stream().ok()?;
    let dict = &stream.dict;
    if dict.get(b"Subtype").ok()?.as_name().ok()? != b"Image" {
        return None;
    }
    if dict.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false)
        || dict.has(b"Mask")
        || dict.has(b"Decode")
        || dict.get(b"BitsPerComponent").ok()?.as_i64().ok()? != 8
    {
        return None;
    }
    let (width, height) = size_of(dict)?;
    let n = components(doc, dict.get(b"ColorSpace").ok()?)?;
    let image = pixels(doc, stream, width, height, n)?;
    let long = width.max(height);
    let image = if long > max {
        let scale = |v: u32| ((v as u64 * max as u64 + long as u64 / 2) / long as u64).max(1) as u32;
        image.resize_exact(scale(width), scale(height), FilterType::Triangle)
    } else {
        image
    };
    let gray = n == 1;
    let mut jpeg = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, quality);
    if gray {
        encoder.encode_image(&image.to_luma8()).ok()?;
    } else {
        encoder.encode_image(&image.to_rgb8()).ok()?;
    }
    if jpeg.len() >= stream.content.len() {
        return None;
    }
    let (nw, nh) = (image.width(), image.height());
    // Its transparency mask is scaled to the same size (kept lossless), or the picture is left
    // alone: a picture and its mask of different sizes show badly in some viewers.
    let mask = match smask_id(dict) {
        None => None,
        Some(mid) => {
            let ms = doc.get_object(mid).ok()?.as_stream().ok()?;
            if ms.dict.has(b"Matte") || ms.dict.get(b"BitsPerComponent").ok()?.as_i64().ok()? != 8 {
                return None;
            }
            let (mw, mh) = size_of(&ms.dict)?;
            let m = pixels(doc, ms, mw, mh, 1)?;
            let m = if (mw, mh) == (nw, nh) { m } else { m.resize_exact(nw, nh, FilterType::Triangle) };
            Some((mid, m.to_luma8().into_raw()))
        }
    };
    Some(Redone { jpeg, width: nw, height: nh, gray, mask })
}

/// Writes a smaller copy of `input` to `output`. Returns how many pictures were redone.
pub fn compress(input: &Path, output: &Path, level: &str) -> Result<usize, String> {
    let (max, quality) = settings(level);
    let mut doc = Document::load(input).map_err(|e| format!("cannot read the PDF: {e}"))?;
    if doc.is_encrypted() {
        return Err("password-protected".into());
    }
    let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    // Masks are redone with their picture, never on their own; a mask two pictures share is
    // left alone with both pictures.
    let mut masks: std::collections::HashMap<ObjectId, usize> = std::collections::HashMap::new();
    for mid in doc.objects.values().filter_map(|o| o.as_stream().ok()).filter_map(|s| smask_id(&s.dict)) {
        *masks.entry(mid).or_default() += 1;
    }
    let mut done = 0;
    for id in ids {
        let shared_mask = doc
            .get_object(id)
            .ok()
            .and_then(|o| o.as_stream().ok())
            .and_then(|s| smask_id(&s.dict))
            .is_some_and(|mid| masks.get(&mid).copied().unwrap_or(0) > 1);
        if masks.contains_key(&id) || shared_mask {
            continue;
        }
        let Some(new) = redo(&doc, id, max, quality) else { continue };
        if let Some((mid, grey)) = &new.mask {
            if let Ok(Object::Stream(ms)) = doc.get_object_mut(*mid) {
                ms.dict.remove(b"Filter");
                ms.dict.remove(b"DecodeParms");
                ms.dict.set("Width", Object::Integer(new.width as i64));
                ms.dict.set("Height", Object::Integer(new.height as i64));
                ms.set_content(grey.clone());
                ms.allows_compression = true;
                let _ = ms.compress();
            }
        }
        if let Ok(Object::Stream(stream)) = doc.get_object_mut(id) {
            let dict = &mut stream.dict;
            dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
            dict.remove(b"DecodeParms");
            dict.set("Width", Object::Integer(new.width as i64));
            dict.set("Height", Object::Integer(new.height as i64));
            dict.set("BitsPerComponent", Object::Integer(8));
            dict.set(
                "ColorSpace",
                Object::Name(if new.gray { b"DeviceGray".to_vec() } else { b"DeviceRGB".to_vec() }),
            );
            stream.set_content(new.jpeg);
            stream.allows_compression = false;
            done += 1;
        }
    }
    if done == 0 {
        return Ok(0);
    }
    doc.save(output).map_err(|e| format!("cannot save the PDF: {e}"))?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Stream};

    /// A one-page PDF with one big RGB picture stored as plain compressed pixels.
    fn sample_pdf(path: &Path) {
        let mut doc = Document::with_version("1.5");
        let (w, h) = (2400u32, 1600u32);
        let mut seed: u32 = 7;
        let mut pixels = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..w * h {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let [r, g, b, _] = seed.to_le_bytes();
            pixels.extend_from_slice(&[r, g, b]);
        }
        let mut image = Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8i64,
            },
            pixels,
        );
        image.compress().unwrap();
        // A transparency mask at a different size than the picture.
        let mut mask = Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 1200i64, "Height" => 800i64,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8i64,
            },
            vec![200u8; 1200 * 800],
        );
        mask.compress().unwrap();
        let mask_id = doc.add_object(mask);
        image.dict.set("SMask", Object::Reference(mask_id));
        let image_id = doc.add_object(image);
        let content = doc.add_object(Stream::new(dictionary! {}, b"q 600 0 0 400 0 0 cm /Im0 Do Q".to_vec()));
        let pages_id = doc.new_object_id();
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content,
            "MediaBox" => vec![Object::Integer(0), Object::Integer(0), Object::Integer(600), Object::Integer(400)],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => image_id } },
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1i64 }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        doc.save(path).unwrap();
    }

    #[test]
    fn png_row_filters_are_undone() {
        // Two rows of two grey pixels: [10, 20] with Sub, [15, 25] with Up; then Average, Paeth.
        let data = [1, 10, 10, 2, 5, 5, 3, 1, 1, 4, 0, 0];
        let out = unpredict_png(&data, 2, 1).unwrap();
        assert_eq!(out, vec![10, 20, 15, 25, 8, 17, 8, 17]);
        assert!(unpredict_png(&[9, 0, 0], 2, 1).is_none());
    }

    #[test]
    fn pictures_inside_get_smaller() {
        let dir = std::env::temp_dir().join(format!("hl-compress-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.pdf");
        let output = dir.join("out.pdf");
        sample_pdf(&input);
        assert_eq!(compress(&input, &output, "small").unwrap(), 1);
        let before = std::fs::metadata(&input).unwrap().len();
        let after = std::fs::metadata(&output).unwrap().len();
        assert!(after < before / 2, "{before} -> {after}");
        let back = Document::load(&output).unwrap();
        let picture = back
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .find(|s| {
                s.dict.get(b"Subtype").and_then(|n| n.as_name()).ok() == Some(b"Image".as_slice())
                    && s.dict.get(b"ColorSpace").and_then(|n| n.as_name()).ok() == Some(b"DeviceRGB".as_slice())
            })
            .unwrap();
        assert_eq!(picture.dict.get(b"Width").unwrap().as_i64().unwrap(), 1400);
        let mask = back.get_object(smask_id(&picture.dict).unwrap()).unwrap().as_stream().unwrap();
        assert_eq!(mask.dict.get(b"Width").unwrap().as_i64().unwrap(), 1400);
        assert_eq!(mask.dict.get(b"Height").unwrap().as_i64().unwrap(), 933);
        assert_eq!(mask.decompressed_content().unwrap().len(), 1400 * 933);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
