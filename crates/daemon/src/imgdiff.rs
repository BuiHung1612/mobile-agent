//! Pixel comparison of two screenshots, for `screenshot --diff`.
//!
//! Both images are decoded to RGB8 (PNG or JPEG, by their first bytes). A
//! pixel counts as changed when any channel differs by more than
//! [`TOLERANCE`], which absorbs JPEG noise between two shots of one screen.

use std::io::Cursor;

/// The largest channel difference that is no change: a JPEG of an
/// unchanged screen differs from another by a few levels per channel.
pub const TOLERANCE: u8 = 24;

/// A decoded image: `width * height * 3` bytes, RGB, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A pixel rectangle: x, y, width, height.
pub type Area = (u32, u32, u32, u32);

/// How two images of one size differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    /// Pixels that changed, outside the ignored areas.
    pub changed: u64,
    /// Pixels compared: all but the ignored ones.
    pub compared: u64,
    /// The smallest rectangle holding every changed pixel.
    pub bounds: Option<Area>,
}

impl Diff {
    /// Changed pixels as a percentage of those compared.
    pub fn percent(&self) -> f64 {
        if self.compared == 0 {
            0.0
        } else {
            self.changed as f64 * 100.0 / self.compared as f64
        }
    }
}

/// Decodes a PNG or a JPEG.
pub fn decode(bytes: &[u8]) -> Result<Rgb, String> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        decode_png(bytes)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        decode_jpeg(bytes)
    } else {
        Err("not a PNG or a JPEG".into())
    }
}

fn decode_png(bytes: &[u8]) -> Result<Rgb, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buffer = vec![0; reader.output_buffer_size().ok_or("the PNG is too large")?];
    let frame = reader.next_frame(&mut buffer).map_err(|e| e.to_string())?;
    let data = &buffer[..frame.buffer_size()];
    let pixels = match frame.color_type {
        png::ColorType::Rgb => data.to_vec(),
        png::ColorType::Rgba => data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g]).collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0]])
            .collect(),
        png::ColorType::Indexed => return Err("an indexed PNG was not expanded".into()),
    };
    Ok(Rgb {
        width: frame.width,
        height: frame.height,
        pixels,
    })
}

fn decode_jpeg(bytes: &[u8]) -> Result<Rgb, String> {
    let mut decoder =
        zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(bytes));
    let pixels = decoder.decode().map_err(|e| format!("{e:?}"))?;
    let info = decoder.info().ok_or("the JPEG has no header")?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    if pixels.len() != (width * height * 3) as usize {
        return Err("the JPEG did not decode to RGB".into());
    }
    Ok(Rgb {
        width,
        height,
        pixels,
    })
}

/// Compares `base` with `now`, which must be of one size, leaving out the
/// `ignore` areas. Returns what changed and an image of it: `now` dimmed,
/// the changed pixels red, the ignored areas blue.
pub fn compare(base: &Rgb, now: &Rgb, ignore: &[Area]) -> (Diff, Rgb) {
    assert_eq!((base.width, base.height), (now.width, now.height));
    let (width, height) = (now.width, now.height);
    let mut overlay = Vec::with_capacity(now.pixels.len());
    let mut diff = Diff {
        changed: 0,
        compared: 0,
        bounds: None,
    };
    let mut corners: Option<(u32, u32, u32, u32)> = None;
    for y in 0..height {
        for x in 0..width {
            let i = ((y * width + x) * 3) as usize;
            let (a, b) = (&base.pixels[i..i + 3], &now.pixels[i..i + 3]);
            let dim = [b[0] / 3 + 170, b[1] / 3 + 170, b[2] / 3 + 170];
            if ignore
                .iter()
                .any(|&(ix, iy, iw, ih)| x >= ix && x < ix + iw && y >= iy && y < iy + ih)
            {
                overlay.extend([dim[0] / 2, dim[1] / 2, 255]);
                continue;
            }
            diff.compared += 1;
            let moved = a.iter().zip(b).any(|(p, q)| p.abs_diff(*q) > TOLERANCE);
            if moved {
                diff.changed += 1;
                corners = Some(match corners {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
                overlay.extend([255, 0, 0]);
            } else {
                overlay.extend(dim);
            }
        }
    }
    diff.bounds = corners.map(|(x0, y0, x1, y1)| (x0, y0, x1 - x0 + 1, y1 - y0 + 1));
    (
        diff,
        Rgb {
            width,
            height,
            pixels: overlay,
        },
    )
}

/// Encodes `image` as a PNG.
pub fn encode_png(image: &Rgb) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&image.pixels)
        .map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgb: [u8; 3]) -> Rgb {
        Rgb {
            width,
            height,
            pixels: rgb.repeat((width * height) as usize),
        }
    }

    fn paint(image: &mut Rgb, (x, y, w, h): Area, rgb: [u8; 3]) {
        for row in y..y + h {
            for col in x..x + w {
                let i = ((row * image.width + col) * 3) as usize;
                image.pixels[i..i + 3].copy_from_slice(&rgb);
            }
        }
    }

    #[test]
    fn equal_images_differ_nowhere_and_noise_below_the_tolerance_is_no_change() {
        let base = solid(10, 10, [100, 100, 100]);
        let (diff, _) = compare(&base, &base, &[]);
        assert_eq!((diff.changed, diff.compared, diff.bounds), (0, 100, None));
        let noisy = solid(10, 10, [100 + TOLERANCE, 100, 100 - TOLERANCE]);
        assert_eq!(compare(&base, &noisy, &[]).0.changed, 0);
    }

    #[test]
    fn a_change_is_counted_and_bounded_and_an_ignored_area_hides_it() {
        let base = solid(10, 10, [0, 0, 0]);
        let mut now = base.clone();
        paint(&mut now, (2, 3, 4, 2), [255, 255, 255]);
        let (diff, overlay) = compare(&base, &now, &[]);
        assert_eq!((diff.changed, diff.bounds), (8, Some((2, 3, 4, 2))));
        assert_eq!(diff.percent(), 8.0);
        assert_eq!(
            &overlay.pixels[((3 * 10 + 2) * 3) as usize..][..3],
            [255, 0, 0]
        );
        let (hidden, _) = compare(&base, &now, &[(0, 3, 10, 2)]);
        assert_eq!((hidden.changed, hidden.compared), (0, 80));
    }

    #[test]
    fn a_png_round_trips_and_a_jpeg_decodes_to_its_size() {
        let mut image = solid(16, 8, [10, 20, 30]);
        paint(&mut image, (0, 0, 4, 4), [200, 100, 50]);
        assert_eq!(decode(&encode_png(&image).unwrap()).unwrap(), image);
        assert!(decode(b"GIF89a").is_err());
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 90)
            .encode(&image.pixels, 16, 8, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        let back = decode(&jpeg).unwrap();
        assert_eq!((back.width, back.height), (16, 8));
        assert_eq!(compare(&image, &back, &[]).0.changed, 0);
    }
}
