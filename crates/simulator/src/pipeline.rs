//! The frame pipeline's pixel work, which needs no Simulator: views of BGRA
//! frames, sizing, the box downscale, the change hashes and the read
//! throttle. Ported from spikes S2 and S3.

use std::fmt;
use std::time::{Duration, Instant};

use crate::model::IgnoreRegion;

/// Longer side, in pixels, of the thumbnail the settle hash is taken from.
pub const HASH_DIM: usize = 32;

/// The share of a portrait frame's height the status bar takes, rounded up:
/// 59 of 874 points on an iPhone 17 (spike S3).
pub const STATUS_BAR_FRACTION: f64 = 0.075;

/// A borrowed BGRA8 frame whose rows are `stride` bytes apart.
#[derive(Clone, Copy, Debug)]
pub struct FrameView<'a> {
    data: &'a [u8],
    width: usize,
    height: usize,
    stride: usize,
}

/// Why a buffer cannot be viewed as a BGRA frame.
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    Empty,
    StrideTooSmall { stride: usize, row_bytes: usize },
    BufferTooShort { len: usize, needed: usize },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::Empty => write!(f, "the frame has no pixels"),
            FrameError::StrideTooSmall { stride, row_bytes } => {
                write!(f, "stride {stride} is below the row size {row_bytes}")
            }
            FrameError::BufferTooShort { len, needed } => {
                write!(
                    f,
                    "the buffer holds {len} bytes and the frame needs {needed}"
                )
            }
        }
    }
}

impl<'a> FrameView<'a> {
    /// Views `data` as `width` x `height` BGRA pixels. The last row may omit
    /// its padding, so `data` needs `stride * (height - 1) + width * 4` bytes.
    pub fn new(
        data: &'a [u8],
        width: usize,
        height: usize,
        stride: usize,
    ) -> Result<FrameView<'a>, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::Empty);
        }
        let row_bytes = width * 4;
        if stride < row_bytes {
            return Err(FrameError::StrideTooSmall { stride, row_bytes });
        }
        let needed = stride * (height - 1) + row_bytes;
        if data.len() < needed {
            return Err(FrameError::BufferTooShort {
                len: data.len(),
                needed,
            });
        }
        Ok(FrameView {
            data,
            width,
            height,
            stride,
        })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    #[cfg(test)]
    pub fn stride(&self) -> usize {
        self.stride
    }

    /// The frame from row `top` down.
    ///
    /// # Panics
    /// When `top` leaves no rows.
    pub fn rows_from(&self, top: usize) -> FrameView<'a> {
        assert!(
            top < self.height,
            "rows_from({top}) of a {}-row frame",
            self.height
        );
        FrameView {
            data: &self.data[top * self.stride..],
            width: self.width,
            height: self.height - top,
            stride: self.stride,
        }
    }

    /// Row `y` without its padding.
    fn row(&self, y: usize) -> &'a [u8] {
        let start = y * self.stride;
        &self.data[start..start + self.width * 4]
    }
}

/// The size that fits `width` x `height` inside `max_dim` on the longer side,
/// keeping the aspect ratio. Never upscales; `max_dim == 0` means native.
pub fn fit_within(width: usize, height: usize, max_dim: usize) -> (usize, usize) {
    let longer = width.max(height);
    if max_dim == 0 || longer <= max_dim {
        return (width, height);
    }
    let side = |length: usize| ((length * max_dim + longer / 2) / longer).max(1);
    (side(width), side(height))
}

/// Box-filters `src` down to `dst_width` x `dst_height` into `dst` as packed
/// BGRA: each output pixel is the rounded mean of the source pixels it
/// covers. At the source size this copies the rows without their padding.
///
/// # Panics
/// When the destination is empty or larger than the source in either axis.
pub fn scale_bgra(src: &FrameView<'_>, dst_width: usize, dst_height: usize, dst: &mut Vec<u8>) {
    assert!(
        (1..=src.width).contains(&dst_width) && (1..=src.height).contains(&dst_height),
        "scale_bgra only downscales: {}x{} to {dst_width}x{dst_height}",
        src.width,
        src.height
    );
    dst.clear();
    dst.reserve(dst_width * dst_height * 4);
    if dst_width == src.width && dst_height == src.height {
        for y in 0..src.height {
            dst.extend_from_slice(src.row(y));
        }
        return;
    }
    // Output pixel (ox, oy) covers source columns x_bounds[ox]..x_bounds[ox + 1]
    // and rows y_bounds[oy]..y_bounds[oy + 1], so every source pixel lands in
    // exactly one output pixel. Each output row first sums its source rows
    // per column, a widening add the compiler vectorizes; each output pixel
    // then sums its columns and divides by its pixel count.
    let x_bounds: Vec<usize> = (0..=dst_width).map(|x| x * src.width / dst_width).collect();
    let y_bounds: Vec<usize> = (0..=dst_height)
        .map(|y| y * src.height / dst_height)
        .collect();
    let widest = x_bounds.windows(2).map(|c| c[1] - c[0]).max().unwrap_or(1);
    let tallest = y_bounds.windows(2).map(|r| r[1] - r[0]).max().unwrap_or(1);
    dst.resize(dst_width * dst_height * 4, 0);
    // The frames the driver delivers, 2.6 times smaller than the display,
    // take the fast path: at most four columns a pixel, 16-bit column sums,
    // which hold while a span has at most 257 rows, and 32-bit reciprocals,
    // which hold for counts up to 181.
    match widest {
        1..=4 if tallest <= 257 && widest * tallest <= NARROW_COUNTS => match widest {
            1 => fast_rows::<1>(src, &x_bounds, &y_bounds, dst),
            2 => fast_rows::<2>(src, &x_bounds, &y_bounds, dst),
            3 => fast_rows::<3>(src, &x_bounds, &y_bounds, dst),
            _ => fast_rows::<4>(src, &x_bounds, &y_bounds, dst),
        },
        _ => general_rows(src, &x_bounds, &y_bounds, dst),
    }
}

/// The largest pixel count whose reciprocal takes 32 bits (see `Divisor`).
const NARROW_COUNTS: usize = 181;

/// For spans of at most `W` columns and counts of at most 181: every output
/// pixel sums exactly `W` columns, those past its own span weighted by zero,
/// so the loop has no branch for the alternating span lengths to
/// mispredict, and the division is one 32-bit multiply and shift. The
/// arithmetic wraps explicitly: nothing overflows, and debug builds skip
/// their overflow checks and vectorize.
fn fast_rows<const W: usize>(
    src: &FrameView<'_>,
    x_bounds: &[usize],
    y_bounds: &[usize],
    dst: &mut [u8],
) {
    let columns: Vec<(usize, u32)> = x_bounds
        .windows(2)
        .map(|c| (c[0], (c[1] - c[0]) as u32))
        .collect();
    // Zeros past the last column keep the last pixel's weighted reads in
    // bounds.
    let mut column_sums = vec![0u16; (src.width + W) * 4];
    // (half, multiplier) per output pixel, for each row span length met.
    let mut divisors: Vec<(usize, Vec<(u32, u32)>)> = Vec::new();
    let row_width = columns.len() * 4;
    for (rows, out) in y_bounds.windows(2).zip(dst.chunks_exact_mut(row_width)) {
        let (top, bottom) = (rows[0], rows[1]);
        for (sum, &byte) in column_sums.iter_mut().zip(src.row(top)) {
            *sum = u16::from(byte);
        }
        for y in top + 1..bottom {
            for (sum, &byte) in column_sums.iter_mut().zip(src.row(y)) {
                *sum = sum.wrapping_add(u16::from(byte));
            }
        }
        let span = bottom - top;
        if !divisors.iter().any(|(length, _)| *length == span) {
            let row = columns
                .iter()
                .map(|&(_, width)| {
                    let count = width * span as u32;
                    (count / 2, (1 << 23) / count + 1)
                })
                .collect();
            divisors.push((span, row));
        }
        let row_divisors = &divisors
            .iter()
            .find(|(length, _)| *length == span)
            .expect("the row's divisors were just made")
            .1;
        // Both hold whole pixels, so neither leaves a remainder.
        let (sums_by_column, _) = column_sums.as_chunks::<4>();
        let (pixels, _) = out.as_chunks_mut::<4>();
        for ((pixel, &(left, width)), &(half, multiplier)) in
            pixels.iter_mut().zip(&columns).zip(row_divisors)
        {
            let mut total = [0u32; 4];
            for (index, sums) in sums_by_column[left..left + W].iter().enumerate() {
                let weight = u32::from((index as u32) < width);
                for (total, &sum) in total.iter_mut().zip(sums) {
                    *total = total.wrapping_add(u32::from(sum).wrapping_mul(weight));
                }
            }
            for (out, total) in pixel.iter_mut().zip(total) {
                *out = (total.wrapping_add(half).wrapping_mul(multiplier) >> 23) as u8;
            }
        }
    }
}

/// Any other downscale, such as a thumbnail: 32-bit column sums, each span
/// summed at its own length, and `Divisor` for any count.
fn general_rows(src: &FrameView<'_>, x_bounds: &[usize], y_bounds: &[usize], dst: &mut [u8]) {
    let mut column_sums = vec![0u32; src.width * 4];
    let row_width = (x_bounds.len() - 1) * 4;
    for (rows, out) in y_bounds.windows(2).zip(dst.chunks_exact_mut(row_width)) {
        let (top, bottom) = (rows[0], rows[1]);
        for (sum, &byte) in column_sums.iter_mut().zip(src.row(top)) {
            *sum = u32::from(byte);
        }
        for y in top + 1..bottom {
            for (sum, &byte) in column_sums.iter_mut().zip(src.row(y)) {
                *sum = sum.wrapping_add(u32::from(byte));
            }
        }
        let span = bottom - top;
        // Both hold whole pixels, so neither leaves a remainder.
        let (sums_by_column, _) = column_sums.as_chunks::<4>();
        let (pixels, _) = out.as_chunks_mut::<4>();
        for (pixel, columns) in pixels.iter_mut().zip(x_bounds.windows(2)) {
            let mut total = [0u32; 4];
            for sums in &sums_by_column[columns[0]..columns[1]] {
                for (total, &sum) in total.iter_mut().zip(sums) {
                    *total = total.wrapping_add(sum);
                }
            }
            let divisor = Divisor::new((columns[1] - columns[0]) * span);
            *pixel = divisor.rounded(total);
        }
    }
}

/// Division by a pixel count, rounded to nearest with halves up, done as a
/// multiplication. With `m = floor(2^k / count) + 1`, `(n * m) >> k` equals
/// `n / count` for every `n` below `256 * count`, as a mean of bytes is,
/// once `2^k >= 256 * count^2`: the error `n / 2^k` stays below the `1 /
/// count` that separates two quotients. Counts up to 181 take `k = 23` and
/// 32-bit products, which vectorize; counts below 2^20 take `k = 48` and
/// 64-bit products; larger counts divide.
#[derive(Clone, Copy, Debug)]
enum Divisor {
    Narrow { half: u32, multiplier: u32 },
    Wide { half: u32, multiplier: u64 },
    Exact { count: u32 },
}

impl Divisor {
    fn new(count: usize) -> Divisor {
        let count = count as u32;
        let half = count / 2;
        if count <= 181 {
            Divisor::Narrow {
                half,
                multiplier: (1 << 23) / count + 1,
            }
        } else if count < 1 << 20 {
            Divisor::Wide {
                half,
                multiplier: (1 << 48) / u64::from(count) + 1,
            }
        } else {
            Divisor::Exact { count }
        }
    }

    fn rounded(self, totals: [u32; 4]) -> [u8; 4] {
        match self {
            // The products fit, as the type's comment shows, so the wrapping
            // operations only spare debug builds their overflow checks.
            Divisor::Narrow { half, multiplier } => {
                totals.map(|total| (total.wrapping_add(half).wrapping_mul(multiplier) >> 23) as u8)
            }
            Divisor::Wide { half, multiplier } => totals.map(|total| {
                (u64::from(total.wrapping_add(half)).wrapping_mul(multiplier) >> 48) as u8
            }),
            Divisor::Exact { count } => totals.map(|total| ((total + count / 2) / count) as u8),
        }
    }
}

/// 64-bit FNV-1a over the blue, green and red bytes of a box-filtered
/// thumbnail whose longer side is `HASH_DIM`. A change must move some
/// thumbnail cell's mean by half a level to alter it, so one typed glyph
/// usually does not (S3 needed a 512-pixel thumbnail to see typing).
pub fn thumbnail_hash(frame: &FrameView<'_>) -> u64 {
    thumbnail_hash_ignoring(frame, None)
}

/// [`thumbnail_hash`] with the thumbnail cells inside `region` left out, as
/// a focused field's blinking caret must not change it.
pub fn thumbnail_hash_ignoring(frame: &FrameView<'_>, region: Option<IgnoreRegion>) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let (width, height) = fit_within(frame.width, frame.height, HASH_DIM);
    let mut thumbnail = Vec::with_capacity(width * height * 4);
    scale_bgra(frame, width, height, &mut thumbnail);
    let (pixels, _) = thumbnail.as_chunks::<4>();
    // A cell is out when its centre lies in the region.
    let inside = |cell: usize| {
        region.is_some_and(|region| {
            let x = ((cell % width) as f32 + 0.5) / width as f32;
            let y = ((cell / width) as f32 + 0.5) / height as f32;
            x >= region.left && x <= region.right && y >= region.top && y <= region.bottom
        })
    };
    pixels
        .iter()
        .enumerate()
        .filter(|&(cell, _)| !inside(cell))
        .flat_map(|(_, &[blue, green, red, _alpha])| [blue, green, red])
        .fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
        })
}

/// A hash of every byte of packed pixels, so any change at the delivered
/// resolution alters it: the test for whether the display updated.
pub fn pixels_hash(pixels: &[u8]) -> u64 {
    // Each word goes through an xor, a multiply and a rotation, which spreads
    // a change of any bit over the whole state. Four independent lanes keep
    // the multiplier busy instead of waiting on one chain: about 0.1 ms for a
    // 460x1000 frame.
    const MULTIPLIER: u64 = 0x9E37_79B9_7F4A_7C15;
    let mix = |state: u64, word: u64| (state ^ word).wrapping_mul(MULTIPLIER).rotate_left(29);
    let seed = (pixels.len() as u64).wrapping_mul(MULTIPLIER);
    let mut lanes = [seed, seed ^ 1, seed ^ 2, seed ^ 3];
    // Whole 32-byte blocks go through the lanes a word each; the bytes after
    // the last whole block are mixed in one at a time.
    let (blocks, tail) = pixels.as_chunks::<32>();
    for block in blocks {
        let (words, _) = block.as_chunks::<8>();
        for (lane, word) in lanes.iter_mut().zip(words) {
            *lane = mix(*lane, u64::from_le_bytes(*word));
        }
    }
    let mut hash = lanes.iter().fold(seed, |hash, &lane| mix(hash, lane));
    for &byte in tail {
        hash = mix(hash, u64::from(byte));
    }
    hash ^ (hash >> 32)
}

/// The rows the status bar takes at the top of a portrait frame.
pub fn status_bar_rows(height: usize) -> usize {
    (height as f64 * STATUS_BAR_FRACTION).ceil() as usize
}

/// The thumbnail hash of the frame below the status bar, whose clock changes
/// on its own and must not keep a screen from settling (S3).
pub fn content_hash(frame: &FrameView<'_>) -> u64 {
    content_hash_ignoring(frame, None)
}

/// [`content_hash`] leaving `region`, fractions of the whole frame, out.
pub fn content_hash_ignoring(frame: &FrameView<'_>, region: Option<IgnoreRegion>) -> u64 {
    let top = status_bar_rows(frame.height);
    if top >= frame.height {
        return thumbnail_hash_ignoring(frame, region);
    }
    // The region's fractions are of the whole frame, the hashed rows start
    // below the status bar.
    let (full, below) = (frame.height as f32, (frame.height - top) as f32);
    let below_the_bar = |fraction: f32| ((fraction * full - top as f32) / below).clamp(0.0, 1.0);
    let region = region.map(|region| IgnoreRegion {
        top: below_the_bar(region.top),
        bottom: below_the_bar(region.bottom),
        ..region
    });
    thumbnail_hash_ignoring(&frame.rows_from(top), region)
}

/// When a throttled reader reads. Late reads tear, because the render server
/// writes the surface without waiting for a reader's lock (S2), so a reader
/// skips presents instead of delaying them: after a read it sleeps through
/// three quarters of the interval and reads on the first present after that.
/// A present that arrived during the sleep is read only if no fresh one
/// follows, since then the display has stopped changing and nothing can tear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Throttle {
    interval: Option<Duration>,
}

impl Throttle {
    /// At most `max_fps` reads a second; 0 reads every present.
    pub fn new(max_fps: u32) -> Throttle {
        Throttle {
            interval: (max_fps > 0).then(|| Duration::from_secs_f64(1.0 / f64::from(max_fps))),
        }
    }

    #[cfg(test)]
    pub fn interval(&self) -> Option<Duration> {
        self.interval
    }

    /// Until when a reader that read at `last` sleeps; presents before then
    /// are stale. `None` when unthrottled.
    pub fn resume_at(&self, last: Instant) -> Option<Instant> {
        self.interval.map(|interval| last + interval.mul_f64(0.75))
    }

    /// How long a resumed reader waits for a fresh present before it reads a
    /// stale one.
    pub fn fresh_wait(&self) -> Duration {
        // A quarter of the interval brings the next scheduled read; the margin
        // covers a present that lands just after it.
        self.interval.map_or(Duration::ZERO, |interval| {
            interval / 4 + Duration::from_millis(2)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width` x `height` BGRA buffer with `pad` bytes of 0xAB after each
    /// row, filled by `pixel(x, y)`. Returns the buffer and its stride.
    fn frame(
        width: usize,
        height: usize,
        pad: usize,
        pixel: impl Fn(usize, usize) -> [u8; 4],
    ) -> (Vec<u8>, usize) {
        let stride = width * 4 + pad;
        let mut data = vec![0xAB; stride * height];
        for y in 0..height {
            for x in 0..width {
                let at = y * stride + x * 4;
                data[at..at + 4].copy_from_slice(&pixel(x, y));
            }
        }
        (data, stride)
    }

    fn view(data: &[u8], w: usize, h: usize, stride: usize) -> FrameView<'_> {
        FrameView::new(data, w, h, stride).expect("a valid frame")
    }

    fn scaled(data: &[u8], w: usize, h: usize, stride: usize, dw: usize, dh: usize) -> Vec<u8> {
        let mut out = Vec::new();
        scale_bgra(&view(data, w, h, stride), dw, dh, &mut out);
        out
    }

    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    #[test]
    fn a_view_accepts_an_unpadded_last_row() {
        let data = [0u8; 8 + 8];
        let frame = view(&data, 2, 2, 8);
        assert_eq!((frame.width(), frame.height(), frame.stride()), (2, 2, 8));
        let short_last_row = [0u8; 12 + 8];
        assert!(FrameView::new(&short_last_row, 2, 2, 12).is_ok());
    }

    #[test]
    fn a_view_refuses_bad_geometry() {
        assert_eq!(
            FrameView::new(&[0; 15], 2, 2, 8).unwrap_err(),
            FrameError::BufferTooShort {
                len: 15,
                needed: 16
            }
        );
        assert_eq!(
            FrameView::new(&[0; 64], 4, 2, 8).unwrap_err(),
            FrameError::StrideTooSmall {
                stride: 8,
                row_bytes: 16
            }
        );
        assert_eq!(FrameView::new(&[], 0, 2, 8).unwrap_err(), FrameError::Empty);
    }

    #[test]
    fn fit_within_caps_the_longer_side_and_never_upscales() {
        assert_eq!(fit_within(1206, 2622, 1000), (460, 1000));
        assert_eq!(fit_within(2622, 1206, 1000), (1000, 460));
        assert_eq!(fit_within(460, 1000, HASH_DIM), (15, 32));
        assert_eq!(fit_within(300, 600, 1000), (300, 600));
        assert_eq!(fit_within(1206, 2622, 0), (1206, 2622));
        assert_eq!(fit_within(1, 5000, 100), (1, 100));
    }

    #[test]
    fn scaling_averages_the_covered_source_block() {
        let quadrants = |x: usize, y: usize| match (x < 2, y < 2) {
            (true, true) => [10, 20, 30, 255],
            (false, true) => [40, 50, 60, 255],
            (true, false) => [70, 80, 90, 255],
            (false, false) => [100, 110, 120, 255],
        };
        let (data, stride) = frame(4, 4, 0, quadrants);
        assert_eq!(
            scaled(&data, 4, 4, stride, 2, 2),
            vec![
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255
            ]
        );
    }

    #[test]
    fn scaling_rounds_the_mean_half_up() {
        let checker = |x: usize, y: usize| {
            if (x + y).is_multiple_of(2) {
                BLACK
            } else {
                WHITE
            }
        };
        let (data, stride) = frame(2, 2, 0, checker);
        assert_eq!(scaled(&data, 2, 2, stride, 1, 1), vec![128, 128, 128, 255]);
    }

    #[test]
    fn scaling_ignores_stride_padding_and_non_integer_ratios() {
        let (data, stride) = frame(6, 4, 12, |_, _| [1, 2, 3, 255]);
        let out = scaled(&data, 6, 4, stride, 3, 2);
        assert_eq!(out.len(), 3 * 2 * 4);
        assert!(out.as_chunks::<4>().0.iter().all(|&p| p == [1, 2, 3, 255]));

        let (data, stride) = frame(1206, 2622, 40, |_, _| [9, 8, 7, 255]);
        let out = scaled(&data, 1206, 2622, stride, 460, 1000);
        assert_eq!(out.len(), 460 * 1000 * 4);
        assert!(out.as_chunks::<4>().0.iter().all(|&p| p == [9, 8, 7, 255]));
    }

    #[test]
    fn the_reciprocal_matches_rounded_division_for_every_mean_of_bytes() {
        for count in (1..=1100).chain([4095, 65_536, (1 << 20) - 1, 1 << 20, 3_162_132]) {
            let divisor = Divisor::new(count);
            let count = count as u32;
            let check = |total: u32| {
                let expected = ((total + count / 2) / count) as u8;
                assert_eq!(
                    divisor.rounded([total; 4]),
                    [expected; 4],
                    "{total} / {count}"
                );
            };
            if count <= 1100 {
                (0..=255 * count).for_each(check);
            } else {
                for total in [0, 1, count / 2, count - 1, count, 128 * count, 255 * count] {
                    check(total);
                }
            }
        }
    }

    #[test]
    fn the_fast_path_matches_the_general_one_byte_for_byte() {
        let texture = |x: usize, y: usize| {
            let v = (x * 31 + y * 17 + (x * y) % 97) as u8;
            [v, v.wrapping_mul(3), v ^ 0x5A, 255]
        };
        let (data, stride) = frame(1206, 2622, 40, texture);
        let src = view(&data, 1206, 2622, stride);
        // Spans of up to 3, 2, 4, 5 and 7 columns: every width the entry
        // point sends one way or the other.
        for (dw, dh) in [(460, 1000), (603, 1311), (331, 720), (276, 600), (184, 400)] {
            let x_bounds: Vec<usize> = (0..=dw).map(|x| x * 1206 / dw).collect();
            let y_bounds: Vec<usize> = (0..=dh).map(|y| y * 2622 / dh).collect();
            let mut general = vec![0; dw * dh * 4];
            general_rows(&src, &x_bounds, &y_bounds, &mut general);
            let mut scaled = Vec::new();
            scale_bgra(&src, dw, dh, &mut scaled);
            assert!(scaled == general, "{dw}x{dh} differs");
        }
    }

    #[test]
    fn a_tall_span_sums_in_32_bits() {
        // 600 rows into 1: a column sums 600 bytes, beyond 16 bits.
        let (data, stride) = frame(2, 600, 0, |_, _| WHITE);
        assert_eq!(
            scaled(&data, 2, 600, stride, 1, 1),
            vec![255, 255, 255, 255]
        );
    }

    #[test]
    fn scaling_to_the_source_size_packs_the_rows() {
        let (data, stride) = frame(3, 2, 8, |x, y| [x as u8, y as u8, 7, 255]);
        let expected: Vec<u8> = (0..2)
            .flat_map(|y| (0..3).flat_map(move |x| [x as u8, y as u8, 7, 255]))
            .collect();
        assert_eq!(scaled(&data, 3, 2, stride, 3, 2), expected);
    }

    #[test]
    fn rows_from_drops_the_rows_above_and_keeps_the_stride() {
        let (data, stride) = frame(3, 4, 4, |_, y| [y as u8, 0, 0, 255]);
        let lower = view(&data, 3, 4, stride).rows_from(1);
        assert_eq!(
            (lower.width(), lower.height(), lower.stride()),
            (3, 3, stride)
        );
        let mut copy = Vec::new();
        scale_bgra(&lower, 3, 3, &mut copy);
        let first_column: Vec<u8> = copy.as_chunks::<12>().0.iter().map(|row| row[0]).collect();
        assert_eq!(first_column, vec![1, 2, 3]);
    }

    #[test]
    fn the_thumbnail_hash_ignores_padding_alpha_and_a_single_pixel() {
        let gradient = |x: usize, y: usize| [(x % 256) as u8, (y % 256) as u8, 40, 255];
        let (a, a_stride) = frame(460, 1000, 0, gradient);
        let (b, b_stride) = frame(460, 1000, 64, gradient);
        assert_eq!(
            thumbnail_hash(&view(&a, 460, 1000, a_stride)),
            thumbnail_hash(&view(&b, 460, 1000, b_stride))
        );

        let (opaque, stride) = frame(64, 64, 0, |x, _| [x as u8, 1, 2, 255]);
        let (clear, _) = frame(64, 64, 0, |x, _| [x as u8, 1, 2, 0]);
        assert_eq!(
            thumbnail_hash(&view(&opaque, 64, 64, stride)),
            thumbnail_hash(&view(&clear, 64, 64, stride))
        );

        let (base, stride) = frame(460, 1000, 0, |_, _| BLACK);
        let (dot, _) = frame(460, 1000, 0, |x, y| {
            if (x, y) == (230, 500) { WHITE } else { BLACK }
        });
        assert_eq!(
            thumbnail_hash(&view(&base, 460, 1000, stride)),
            thumbnail_hash(&view(&dot, 460, 1000, stride))
        );
    }

    #[test]
    fn the_thumbnail_hash_changes_when_a_visible_region_changes() {
        let (base, stride) = frame(460, 1000, 0, |_, _| BLACK);
        let (square, _) = frame(460, 1000, 0, |x, y| {
            if (200..260).contains(&x) && (500..560).contains(&y) {
                WHITE
            } else {
                BLACK
            }
        });
        assert_ne!(
            thumbnail_hash(&view(&base, 460, 1000, stride)),
            thumbnail_hash(&view(&square, 460, 1000, stride))
        );
    }

    #[test]
    fn the_pixels_hash_sees_one_changed_byte_anywhere() {
        let (base, _) = frame(460, 1000, 0, |_, _| BLACK);
        let reference = pixels_hash(&base);
        assert_eq!(pixels_hash(&base.clone()), reference, "stable");
        for at in [0, 3, 460 * 4 * 500 + 17, base.len() - 1] {
            let mut changed = base.clone();
            changed[at] ^= 1;
            assert_ne!(pixels_hash(&changed), reference, "byte {at}");
        }
        assert_ne!(
            pixels_hash(&base[..base.len() - 4]),
            reference,
            "length counts"
        );
    }

    #[test]
    fn the_pixels_hash_sees_a_changed_byte_after_the_last_whole_block() {
        // Tails alone and after one or two whole blocks. 60 bytes are a 3x5
        // frame: a pixel count that is not a multiple of 8 leaves a tail.
        for len in [1, 31, 33, 60, 95] {
            let base: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let reference = pixels_hash(&base);
            for at in len - len % 32..len {
                let mut changed = base.clone();
                changed[at] ^= 1;
                assert_ne!(pixels_hash(&changed), reference, "byte {at} of {len}");
            }
        }
    }

    #[test]
    fn the_content_hash_leaves_the_status_bar_out() {
        assert_eq!(status_bar_rows(1000), 75);
        assert_eq!(status_bar_rows(2622), 197);
        let screen = |clock: u8| {
            frame(460, 1000, 0, move |x, y| {
                if y < 40 && x < 50 {
                    [clock, clock, clock, 255]
                } else {
                    [(x % 200) as u8, (y % 200) as u8, 90, 255]
                }
            })
        };
        let (nine, stride) = screen(0);
        let (ten, _) = screen(255);
        let (nine, ten) = (
            view(&nine, 460, 1000, stride),
            view(&ten, 460, 1000, stride),
        );
        assert_ne!(
            thumbnail_hash(&nine),
            thumbnail_hash(&ten),
            "the clock is seen"
        );
        assert_eq!(content_hash(&nine), content_hash(&ten), "and left out");
    }

    #[test]
    fn a_region_left_out_of_the_content_hash_hides_a_caret_and_nothing_else() {
        let screen = |caret: bool, glyph: bool| {
            frame(460, 1000, 0, move |x, y| {
                let in_field = (60..400).contains(&x) && (400..450).contains(&y);
                if caret && x == 100 && (405..445).contains(&y) {
                    [0, 0, 0, 255]
                } else if glyph && (300..360).contains(&x) && (700..760).contains(&y) {
                    [255, 255, 255, 255]
                } else if in_field {
                    [240, 240, 240, 255]
                } else {
                    [(x % 200) as u8, (y % 200) as u8, 90, 255]
                }
            })
        };
        let field = Some(IgnoreRegion {
            left: 40.0 / 460.0,
            top: 390.0 / 1000.0,
            right: 420.0 / 460.0,
            bottom: 460.0 / 1000.0,
        });
        let (off, stride) = screen(false, false);
        let (on, _) = screen(true, false);
        let (elsewhere, _) = screen(false, true);
        let (off, on, elsewhere) = (
            view(&off, 460, 1000, stride),
            view(&on, 460, 1000, stride),
            view(&elsewhere, 460, 1000, stride),
        );
        assert_ne!(content_hash(&off), content_hash(&on), "the caret is seen");
        assert_eq!(
            content_hash_ignoring(&off, field),
            content_hash_ignoring(&on, field),
            "and left out"
        );
        assert_ne!(
            content_hash_ignoring(&off, field),
            content_hash_ignoring(&elsewhere, field),
            "a change outside the region still counts"
        );
        assert_eq!(content_hash_ignoring(&off, None), content_hash(&off));
    }

    #[test]
    fn the_throttle_skips_presents_for_three_quarters_of_its_interval() {
        let unthrottled = Throttle::new(0);
        assert_eq!(unthrottled.interval(), None);
        assert_eq!(unthrottled.resume_at(Instant::now()), None);

        let throttle = Throttle::new(30);
        let interval = throttle.interval().expect("an interval");
        assert!(
            interval.abs_diff(Duration::from_secs_f64(1.0 / 30.0)) < Duration::from_micros(1),
            "{interval:?}"
        );
        let last = Instant::now();
        let resume = throttle.resume_at(last).expect("a resume time");
        assert!(
            (resume - last).abs_diff(interval.mul_f64(0.75)) < Duration::from_micros(1),
            "{:?}",
            resume - last
        );
        assert!(throttle.fresh_wait() > interval / 4);
        assert!(throttle.fresh_wait() < interval / 2);
    }

    /// The value `percent` percent of `sorted` do not exceed, by nearest rank.
    fn percentile(sorted: &[f64], percent: usize) -> f64 {
        sorted[(sorted.len() * percent).div_ceil(100) - 1]
    }

    /// Times the frame reader's pixel work on a textured frame the size of an
    /// iPhone screen, its rows padded as the IOSurface pads them: the
    /// downscale to the delivered 1000-pixel frame, its pixels hash and its
    /// content hash. The checksums show whether two builds computed the same
    /// frames.
    #[test]
    #[ignore = "a measurement; run with --release --ignored --nocapture on a quiet machine"]
    fn measure_the_frame_pipeline() {
        use std::hint::black_box;
        const WARMUP: usize = 10;
        const RUNS: usize = 200;
        let texture = |x: usize, y: usize| {
            let v = (x * 31 + y * 17 + (x * y) % 97) as u8;
            [v, v.wrapping_mul(3), v ^ 0x5A, 255]
        };
        let ms = |from: Instant, to: Instant| (to - from).as_secs_f64() * 1e3;
        // The iPhone 17 of the spikes, whose rows are padded to 4864 bytes
        // (S2), and the 1179x2556 panel of the 6.1-inch iPhone 15 and 16.
        for (width, height, pad) in [(1206, 2622, 40), (1179, 2556, 20)] {
            let (data, stride) = frame(width, height, pad, texture);
            let src = view(&data, width, height, stride);
            let (dw, dh) = fit_within(width, height, 1000);
            let mut scaled = Vec::new();
            let mut samples: [Vec<f64>; 4] = Default::default();
            let (mut pixels, mut content) = (0, 0);
            for run in 0..WARMUP + RUNS {
                let started = Instant::now();
                scale_bgra(black_box(&src), dw, dh, &mut scaled);
                let scaled_at = Instant::now();
                pixels = pixels_hash(black_box(&scaled));
                let hashed_at = Instant::now();
                content = content_hash(&view(black_box(&scaled), dw, dh, dw * 4));
                let done = Instant::now();
                if run >= WARMUP {
                    samples[0].push(ms(started, scaled_at));
                    samples[1].push(ms(scaled_at, hashed_at));
                    samples[2].push(ms(hashed_at, done));
                    samples[3].push(ms(started, done));
                }
            }
            eprintln!("{width}x{height} to {dw}x{dh}, {RUNS} runs:");
            let stages = ["scale", "pixels hash", "content hash", "total"];
            for (stage, samples) in stages.iter().zip(&mut samples) {
                samples.sort_by(f64::total_cmp);
                eprintln!(
                    "  {stage}: p50 {:.3} ms, p95 {:.3} ms",
                    percentile(samples, 50),
                    percentile(samples, 95)
                );
            }
            eprintln!(
                "  checksums: pixels {pixels:016x}, content {content:016x}, source less 3 bytes {:016x}",
                pixels_hash(&data[..data.len() - 3])
            );
        }
    }
}
