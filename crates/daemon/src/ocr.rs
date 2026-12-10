//! Reading text from a screenshot with Apple's Vision framework (`ocr`).
//!
//! Vision answers each line's box as fractions of the image, from its
//! bottom left. The screenshot is the screen scaled by one factor, so the
//! same fractions of the screen's size in points are the box in device
//! points from the top left, whatever size the image was downscaled to;
//! [`to_points`] does that. Only macOS has Vision: elsewhere [`recognize`]
//! answers [`Failed::Unavailable`] and nothing else is attempted.

/// A rectangle in device points from the screen's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One line of text read, with its box in device points.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub text: String,
    pub confidence: f64,
    pub rect: Rect,
}

/// Why nothing was read.
#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    /// This host has no OCR engine.
    Unavailable,
    /// The engine failed on this image.
    Engine(String),
}

/// Fractions `(x, y, width, height)` of an image from its bottom left, as
/// Vision gives a box.
pub type Fractions = (f64, f64, f64, f64);

/// A box as Vision gives it, in device points from the top left of a
/// screen of `screen` points.
pub fn to_points(fractions: Fractions, screen: (f64, f64)) -> Rect {
    let (x, y, w, h) = fractions;
    Rect {
        x: x * screen.0,
        y: (1.0 - y - h) * screen.1,
        width: w * screen.0,
        height: h * screen.1,
    }
}

/// `region` in device points as the fractions of the screen Vision's region
/// of interest takes, from the bottom left. `None` when it is empty or
/// reaches outside the screen.
pub fn region_fractions(region: Rect, screen: (f64, f64)) -> Option<Fractions> {
    let (x, y) = (region.x / screen.0, region.y / screen.1);
    let (w, h) = (region.width / screen.0, region.height / screen.1);
    let inside = x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0 && x + w <= 1.0001 && y + h <= 1.0001;
    inside.then_some((x, (1.0 - y - h).max(0.0), w, h))
}

/// A box Vision gives as fractions of its region of interest (measured on
/// macOS: with one, the boxes are the region's, not the image's), as
/// fractions of the whole image.
pub fn within(boxed: Fractions, region: Option<Fractions>) -> Fractions {
    match region {
        Some((rx, ry, rw, rh)) => (
            rx + boxed.0 * rw,
            ry + boxed.1 * rh,
            boxed.2 * rw,
            boxed.3 * rh,
        ),
        None => boxed,
    }
}

/// Reads the text in `image`, a JPEG or PNG of the whole screen, only
/// within `region` when given (as [`region_fractions`] gives it), its boxes
/// in device points of a screen of `screen` points.
#[cfg(target_os = "macos")]
pub fn recognize(
    image: &[u8],
    accurate: bool,
    region: Option<Fractions>,
    screen: (f64, f64),
) -> Result<Vec<Item>, Failed> {
    let raw = vision::read(image, accurate, region).map_err(Failed::Engine)?;
    let mut items: Vec<Item> = raw
        .into_iter()
        .map(|(text, confidence, boxed)| Item {
            text,
            confidence,
            rect: to_points(within(boxed, region), screen),
        })
        .collect();
    items.sort_by(|a, b| {
        a.rect
            .y
            .total_cmp(&b.rect.y)
            .then(a.rect.x.total_cmp(&b.rect.x))
    });
    Ok(items)
}

#[cfg(not(target_os = "macos"))]
pub fn recognize(
    _image: &[u8],
    _accurate: bool,
    _region: Option<Fractions>,
    _screen: (f64, f64),
) -> Result<Vec<Item>, Failed> {
    Err(Failed::Unavailable)
}

#[cfg(target_os = "macos")]
mod vision {
    use objc2::msg_send;
    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSString};

    use super::Fractions;

    #[link(name = "Vision", kind = "framework")]
    unsafe extern "C" {}

    /// `(text, confidence, box)` of each line.
    type Line = (String, f64, Fractions);

    fn new(class: &'static std::ffi::CStr) -> Result<Retained<AnyObject>, String> {
        let found = AnyClass::get(class).ok_or_else(|| format!("{class:?} is not available"))?;
        // SAFETY: `alloc` then `init` on a Vision class.
        unsafe {
            let allocated: Allocated<AnyObject> = msg_send![found, alloc];
            Ok(msg_send![allocated, init])
        }
    }

    pub fn read(
        image: &[u8],
        accurate: bool,
        region: Option<Fractions>,
    ) -> Result<Vec<Line>, String> {
        autoreleasepool(|_| {
            let data = NSData::with_bytes(image);
            let options = NSDictionary::<NSString, AnyObject>::new();
            let class = AnyClass::get(c"VNImageRequestHandler")
                .ok_or("VNImageRequestHandler is not available")?;
            let request = new(c"VNRecognizeTextRequest")?;
            // SAFETY: Vision's documented selectors with their documented
            // argument types; recognition levels are 0 accurate, 1 fast.
            unsafe {
                let handler: Retained<AnyObject> = {
                    let allocated: Allocated<AnyObject> = msg_send![class, alloc];
                    msg_send![allocated, initWithData: &*data, options: &*options]
                };
                let level: isize = if accurate { 0 } else { 1 };
                let _: () = msg_send![&*request, setRecognitionLevel: level];
                let _: () = msg_send![&*request, setUsesLanguageCorrection: accurate];
                if let Some((x, y, w, h)) = region {
                    let rect = CGRect::new(CGPoint::new(x, y), CGSize::new(w, h));
                    let _: () = msg_send![&*request, setRegionOfInterest: rect];
                }
                let requests = NSArray::from_slice(&[&*request]);
                let done: Result<(), Retained<NSError>> =
                    msg_send![&*handler, performRequests: &*requests, error: _];
                done.map_err(|e| e.localizedDescription().to_string())?;
                let found: Option<Retained<NSArray<AnyObject>>> = msg_send![&*request, results];
                let mut lines = Vec::new();
                for observation in found.iter().flat_map(|found| found.iter()) {
                    let boxed: CGRect = msg_send![&*observation, boundingBox];
                    let top: Retained<NSArray<AnyObject>> =
                        msg_send![&*observation, topCandidates: 1usize];
                    let Some(candidate) = top.iter().next() else {
                        continue;
                    };
                    let text: Retained<NSString> = msg_send![&*candidate, string];
                    let confidence: f32 = msg_send![&*candidate, confidence];
                    lines.push((
                        text.to_string(),
                        f64::from(confidence),
                        (
                            boxed.origin.x,
                            boxed.origin.y,
                            boxed.size.width,
                            boxed.size.height,
                        ),
                    ));
                }
                Ok(lines)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f64, f64) = (402.0, 874.0);

    /// Vision's boxes start at the bottom left of the image; points start
    /// at the top left of the screen, and a downscaled image changes
    /// nothing, since fractions do not depend on the pixels.
    #[test]
    fn a_box_in_fractions_from_the_bottom_left_is_points_from_the_top_left() {
        // The top tenth of the screen, its left half.
        let top_left = to_points((0.0, 0.9, 0.5, 0.1), SCREEN);
        assert_eq!(top_left.x, 0.0);
        assert!(top_left.y.abs() < 1e-9, "{top_left:?}");
        assert!((top_left.width - 201.0).abs() < 1e-9);
        assert!((top_left.height - 87.4).abs() < 1e-9);
        // The bottom right quarter.
        let bottom_right = to_points((0.5, 0.0, 0.5, 0.25), SCREEN);
        assert!((bottom_right.x - 201.0).abs() < 1e-9);
        assert!(
            (bottom_right.y - 874.0 * 0.75).abs() < 1e-9,
            "{bottom_right:?}"
        );
    }

    #[test]
    fn a_region_in_points_is_fractions_from_the_bottom_left_and_must_fit_the_screen() {
        let region = Rect {
            x: 0.0,
            y: 0.0,
            width: 201.0,
            height: 437.0,
        };
        let (x, y, w, h) = region_fractions(region, SCREEN).expect("inside");
        assert_eq!((x, w, h), (0.0, 0.5, 0.5));
        assert!((y - 0.5).abs() < 1e-9, "the top half starts halfway up");
        for (x, width) in [(300.0, 200.0), (0.0, 0.0), (-1.0, 10.0)] {
            let outside = Rect {
                x,
                y: 0.0,
                width,
                height: 10.0,
            };
            assert_eq!(region_fractions(outside, SCREEN), None, "{outside:?}");
        }
    }

    #[test]
    fn a_box_of_a_region_is_placed_inside_the_region() {
        // The right half of the bottom half; a box over its whole left half.
        let region = Some((0.5, 0.0, 0.5, 0.5));
        assert_eq!(within((0.0, 0.0, 0.5, 1.0), region), (0.5, 0.0, 0.25, 0.5));
        assert_eq!(within((0.1, 0.2, 0.3, 0.4), None), (0.1, 0.2, 0.3, 0.4));
    }

    /// A real Vision read of a 402x874 image with "Welcome" at the top left
    /// and "Continue" at the bottom right (made with AppKit, whose origin is
    /// the bottom left): the boxes come out in points from the top left, and
    /// a region reads the same box, so Vision's boxes are fractions of the
    /// whole image under a region of interest too. Also prints the timings.
    #[cfg(target_os = "macos")]
    #[test]
    fn vision_reads_the_fixture_with_boxes_in_points_whole_or_by_region() {
        let image = include_bytes!("../tests/fixtures/ocr.png");
        for accurate in [true, false] {
            let started = std::time::Instant::now();
            let items = recognize(image, accurate, None, SCREEN).expect("read");
            eprintln!("accurate={accurate} whole: {:?}", started.elapsed());
            let find = |items: &[Item], text: &str| {
                items
                    .iter()
                    .find(|item| item.text == text)
                    .unwrap_or_else(|| panic!("{text} in {items:?}"))
                    .rect
            };
            let welcome = find(&items, "Welcome");
            assert!(welcome.x > 30.0 && welcome.x < 60.0, "{welcome:?}");
            assert!(welcome.y > 70.0 && welcome.y < 130.0, "{welcome:?}");
            let whole = find(&items, "Continue");
            assert!(whole.x > 190.0 && whole.x < 215.0, "{whole:?}");
            assert!(whole.y > 725.0 && whole.y < 785.0, "{whole:?}");
            assert!(items[0].text == "Welcome", "top to bottom");

            let bottom = Rect {
                x: 0.0,
                y: 437.0,
                width: 402.0,
                height: 437.0,
            };
            let started = std::time::Instant::now();
            let part =
                recognize(image, accurate, region_fractions(bottom, SCREEN), SCREEN).expect("read");
            eprintln!("accurate={accurate} bottom half: {:?}", started.elapsed());
            assert_eq!(part.len(), 1, "{part:?}");
            let region = find(&part, "Continue");
            assert!((region.x - whole.x).abs() < 3.0, "{region:?} {whole:?}");
            assert!((region.y - whole.y).abs() < 3.0, "{region:?} {whole:?}");
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn without_vision_the_answer_is_a_typed_unavailable() {
        assert_eq!(recognize(b"", true, None, SCREEN), Err(Failed::Unavailable));
    }
}
