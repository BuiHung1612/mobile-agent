//! The phone's screen through the Mac's camera stack: CoreMediaIO's
//! screen-capture allowance makes a USB-attached iPhone show up to
//! AVFoundation as a capture device, the way QuickTime Player records one
//! (`docs/research/ios-device.md`, "AVFoundation through CoreMediaIO's
//! screen-capture allowance").
//!
//! Where the display stream needs iOS 27 and polled screenshots give 14 to 19
//! frames a second, this gives the camera stack's rate with BGRA pictures
//! that go to the frame pipeline as screenshots' do. The stream is lossy, so
//! the pipeline compares thumbnails ([`Pipeline::take_bgra`]).
//!
//! The first capture asks macOS for the Camera permission, for the process
//! that started the daemon: the terminal or app, not the daemon. A prompt
//! nobody expects is the wrong default, so by default (`auto`) the camera is
//! used only when the permission was already given, and screenshots are
//! polled otherwise; `MOBIPILOT_IOS_FRAMES=camera` asks, and `screenshots`
//! never looks.
//!
//! Written against the SDK's headers and idb's and stim's accounts of the
//! same path; not yet run on a phone.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureOutput, AVCaptureSession, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeMuxed, AVMediaTypeVideo,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_media_io::{
    CMIOObjectPropertyAddress, CMIOObjectSetPropertyData,
    kCMIOHardwarePropertyAllowScreenCaptureDevices, kCMIOObjectPropertyElementMain,
    kCMIOObjectPropertyScopeGlobal, kCMIOObjectSystemObject,
};
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString};

use crate::error::{Error, Result};
use crate::frames::{FrameFeed, FrameQueue, Pipeline};
use crate::macos::capture::encode_jpeg;
use crate::model::{Capture, Frame, FrameOptions, FrameStats, Screen};

/// Names the setting: `auto` (the default), `camera` or `screenshots`.
pub const FRAMES_VAR: &str = "MOBIPILOT_IOS_FRAMES";

/// Names the threshold of a thumbnail cell's change (the pipeline's
/// [`crate::frames::CAMERA_THRESHOLD`] by default).
pub const THRESHOLD_VAR: &str = "MOBIPILOT_IOS_CAMERA_THRESHOLD";

/// How long the phone has to show up as a capture device: it comes some time
/// after the allowance is set.
const APPEARS_WITHIN: Duration = Duration::from_secs(4);

/// How long a prompt for the permission is waited on.
const PROMPT_WITHIN: Duration = Duration::from_secs(60);

/// How many pictures wait for the pipeline before the camera's are dropped.
const BACKLOG: usize = 2;

/// Where the frames come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Screenshots only.
    Screenshots,
    /// The camera when the permission is given, else screenshots.
    Auto,
    /// The camera, asking for the permission; no fallback.
    Camera,
}

impl Mode {
    pub(crate) fn from_env() -> Mode {
        Mode::parse(std::env::var(FRAMES_VAR).ok().as_deref())
    }

    fn parse(value: Option<&str>) -> Mode {
        match value.map(str::to_ascii_lowercase).as_deref() {
            Some("screenshots" | "off") => Mode::Screenshots,
            Some("camera") => Mode::Camera,
            _ => Mode::Auto,
        }
    }
}

/// A capture device AVFoundation lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub unique_id: String,
    pub name: String,
}

fn bare(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The candidate that is the phone `udid`, called `name` by its owner: the
/// one whose id holds the UDID (as it did before macOS 27 gave random ids),
/// else the one called `name`, else the only one when the phone's name is not
/// known. Another phone's screen is never taken for it.
pub(crate) fn choose(
    candidates: &[Candidate],
    udid: &str,
    name: Option<&str>,
) -> std::result::Result<usize, String> {
    let wanted = bare(udid);
    if let Some(at) = candidates
        .iter()
        .position(|c| !wanted.is_empty() && bare(&c.unique_id).contains(&wanted))
    {
        return Ok(at);
    }
    match name {
        Some(name) => {
            let named: Vec<usize> = candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| c.name.eq_ignore_ascii_case(name))
                .map(|(at, _)| at)
                .collect();
            match named.as_slice() {
                [one] => Ok(*one),
                [] => Err(format!(
                    "no capture device is called {name:?} ({} listed)",
                    candidates.len()
                )),
                _ => Err(format!(
                    "{} capture devices are called {name:?}",
                    named.len()
                )),
            }
        }
        None => match candidates {
            [one] => {
                let _ = one;
                Ok(0)
            }
            [] => Err("no capture device is listed".to_owned()),
            many => Err(format!(
                "{} capture devices are listed and the phone's name is not known",
                many.len()
            )),
        },
    }
}

/// What the macOS Camera permission says about this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Granted,
    Undecided,
    Refused,
}

pub(crate) fn access() -> Access {
    allow_screen_capture_devices();
    // SAFETY: AVMediaTypeVideo is a constant of the framework.
    let status = unsafe {
        let Some(video) = AVMediaTypeVideo else {
            return Access::Refused;
        };
        AVCaptureDevice::authorizationStatusForMediaType(video)
    };
    match status {
        AVAuthorizationStatus::Authorized => Access::Granted,
        AVAuthorizationStatus::NotDetermined => Access::Undecided,
        _ => Access::Refused,
    }
}

/// Why the camera is not used, for the frame path's status: what stands
/// between the daemon and the phone's screen as a capture device.
pub(crate) fn status() -> (bool, String) {
    match access() {
        Access::Granted => (
            true,
            "the macOS camera permission is given, so frames come from the phone as a capture \
             device"
                .to_owned(),
        ),
        Access::Undecided => (
            false,
            format!(
                "the macOS camera permission is not decided for the process that starts the \
                 daemon; {FRAMES_VAR}=camera asks for it"
            ),
        ),
        Access::Refused => (
            false,
            "the macOS camera permission is refused for the process that starts the daemon: \
             allow it in System Settings, Privacy & Security, Camera"
                .to_owned(),
        ),
    }
}

/// Lets screen capture devices, the phone's screen, be listed to this
/// process. It must come before the process's first use of AVFoundation,
/// even a permission check: after one, the phone is never listed, so every
/// entry point calls it, and it runs once.
fn allow_screen_capture_devices() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(allow_once);
}

fn allow_once() {
    let address = CMIOObjectPropertyAddress {
        mSelector: kCMIOHardwarePropertyAllowScreenCaptureDevices,
        mScope: kCMIOObjectPropertyScopeGlobal,
        mElement: kCMIOObjectPropertyElementMain,
    };
    let allow: u32 = 1;
    // SAFETY: the address and the value outlive the call, and the size is
    // the value's.
    unsafe {
        CMIOObjectSetPropertyData(
            kCMIOObjectSystemObject,
            &raw const address,
            0,
            std::ptr::null(),
            std::mem::size_of::<u32>() as u32,
            (&raw const allow).cast(),
        );
    }
}

/// Asks for the permission, waiting on the prompt.
fn request_access() -> Access {
    let (answer, answered) = mpsc::channel();
    let handler = RcBlock::new(move |granted: Bool| {
        let _ = answer.send(granted.as_bool());
    });
    // SAFETY: the constant is the framework's, the block is kept by the call.
    unsafe {
        if let Some(video) = AVMediaTypeVideo {
            AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &handler);
        }
    }
    match answered.recv_timeout(PROMPT_WITHIN) {
        Ok(true) => Access::Granted,
        Ok(false) => Access::Refused,
        Err(_) => Access::Undecided,
    }
}

/// The capture devices AVFoundation lists as screens, with their ids.
fn listed() -> Vec<(Retained<AVCaptureDevice>, Candidate)> {
    // SAFETY: the constant is the framework's; the devices are read only.
    unsafe {
        let Some(muxed) = AVMediaTypeMuxed else {
            return Vec::new();
        };
        #[allow(deprecated)]
        let devices = AVCaptureDevice::devicesWithMediaType(muxed);
        devices
            .iter()
            .map(|device| {
                let candidate = Candidate {
                    unique_id: device.uniqueID().to_string(),
                    name: device.localizedName().to_string(),
                };
                (device, candidate)
            })
            .collect()
    }
}

/// A picture off the camera: packed BGRA.
struct Picture {
    bgra: Vec<u8>,
    size: (usize, usize),
    at: Instant,
}

struct Ivars {
    pictures: SyncSender<Picture>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class has no
    // Drop implementation.
    #[unsafe(super(NSObject))]
    #[name = "MobipilotCameraDelegate"]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Delegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let at = Instant::now();
            // SAFETY: the sample buffer is live for the call; its image
            // buffer is locked while it is read and copied out.
            let Some(picture) = (unsafe { picture_of(sample, at) }) else {
                return;
            };
            // A pipeline that fell behind loses the picture: the next one
            // is newer.
            match self.ivars().pictures.try_send(picture) {
                Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
            }
        }
    }
);

impl Delegate {
    fn new(pictures: SyncSender<Picture>) -> Retained<Delegate> {
        let this = Self::alloc().set_ivars(Ivars { pictures });
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}

/// The pixels of `sample`, copied into one packed BGRA buffer.
///
/// # Safety
///
/// `sample` must be a live sample buffer.
unsafe fn picture_of(sample: &CMSampleBuffer, at: Instant) -> Option<Picture> {
    // SAFETY: per the caller.
    let buffer = unsafe { sample.image_buffer() }?;
    let (width, height) = (
        CVPixelBufferGetWidth(&buffer),
        CVPixelBufferGetHeight(&buffer),
    );
    if width == 0 || height == 0 {
        return None;
    }
    // SAFETY: the lock makes the base address valid until the unlock.
    unsafe { CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) };
    let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
    let stride = CVPixelBufferGetBytesPerRow(&buffer);
    let bgra = (!base.is_null() && stride >= width * 4).then(|| {
        let mut bgra = Vec::with_capacity(width * height * 4);
        for row in 0..height {
            // SAFETY: the buffer holds `height` rows of `stride` bytes, of
            // which the first `width * 4` are pixels.
            bgra.extend_from_slice(unsafe {
                std::slice::from_raw_parts(base.add(row * stride), width * 4)
            });
        }
        bgra
    });
    // SAFETY: locked above.
    unsafe { CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) };
    bgra.map(|bgra| Picture {
        bgra,
        size: (width, height),
        at,
    })
}

/// What a camera subscription shares between its callback's pipeline thread
/// and its reader.
struct Shared {
    pipeline: Mutex<Pipeline>,
    queue: FrameQueue,
}

impl Shared {
    fn pipeline(&self) -> MutexGuard<'_, Pipeline> {
        self.pipeline.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn run_pipeline(pictures: Receiver<Picture>, shared: Arc<Shared>) {
    while let Ok(picture) = pictures.recv() {
        let frame =
            shared
                .pipeline()
                .take_bgra(&picture.bgra, picture.size, Capture::Camera, picture.at);
        if let Some(frame) = frame
            && shared.queue.push(frame)
        {
            shared.pipeline().dropped();
        }
    }
    shared.queue.close();
}

/// A running capture session and what it holds on to.
struct Running {
    session: Retained<AVCaptureSession>,
    _output: Retained<AVCaptureVideoDataOutput>,
    _delegate: Retained<Delegate>,
    _queue: DispatchRetained<DispatchQueue>,
}

// SAFETY: AVCaptureSession's start and stop may be called from any thread
// (Apple's documentation), and the other objects are only kept alive.
unsafe impl Send for Running {}
unsafe impl Sync for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: the session was started by `start`.
        unsafe { self.session.stopRunning() };
    }
}

struct CameraFeed {
    shared: Arc<Shared>,
    _running: Running,
}

impl FrameFeed for CameraFeed {
    fn next(&self, timeout: Duration) -> Option<Frame> {
        self.shared.queue.pop(timeout)
    }

    fn latest(&self) -> Option<Frame> {
        self.shared.pipeline().latest()
    }

    fn encode(&self, sequence: u64, width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
        let pipeline = self.shared.pipeline();
        let held = pipeline
            .held(sequence)
            .ok_or_else(|| Error::InvalidArgument {
                reason: format!(
                    "frame {sequence} is no longer held; ask for the latest frame again"
                ),
            })?;
        encode_jpeg(
            &held.pixels,
            held.frame.width as usize,
            held.frame.height as usize,
            (width as usize, height as usize),
            quality,
        )
    }

    fn stats(&self) -> FrameStats {
        self.shared.pipeline().stats()
    }

    fn close_connection(&self, _connection: Capture) {}
}

/// Starts the camera's frames for the phone `udid`, named `name`: a
/// subscription, or why there is none.
pub(crate) fn start(
    udid: &str,
    name: Option<&str>,
    mode: Mode,
    options: &FrameOptions,
    screen: Screen,
) -> std::result::Result<crate::frames::FrameStream, String> {
    match (access(), mode) {
        (Access::Granted, _) => {}
        (Access::Undecided, Mode::Camera) => {
            if request_access() != Access::Granted {
                return Err(status().1);
            }
        }
        _ => return Err(status().1),
    }
    allow_screen_capture_devices();
    let started = Instant::now();
    let (device, why) = loop {
        let devices = listed();
        let candidates: Vec<Candidate> = devices.iter().map(|(_, c)| c.clone()).collect();
        let why = match choose(&candidates, udid, name) {
            Ok(at) => break (Some(devices[at].0.clone()), String::new()),
            Err(why) => why,
        };
        if started.elapsed() > APPEARS_WITHIN {
            break (None, why);
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let Some(device) = device else {
        return Err(format!(
            "the phone did not show up as a capture device within {} s: {why}",
            APPEARS_WITHIN.as_secs()
        ));
    };

    let (pictures, backlog) = mpsc::sync_channel(BACKLOG);
    let queue = DispatchQueue::new("mobipilot.camera", None);
    let delegate = Delegate::new(pictures);
    // SAFETY: standard AVFoundation capture setup, off the main thread; each
    // object lives as long as the session, which `Running` holds.
    let running = unsafe {
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device).map_err(|e| {
            format!(
                "the capture device cannot be opened: {}",
                e.localizedDescription()
            )
        })?;
        let session = AVCaptureSession::new();
        if !session.canAddInput(&input) {
            return Err("the capture session takes no input from the phone".to_owned());
        }
        session.addInput(&input);
        let output = AVCaptureVideoDataOutput::new();
        let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        // The CVPixelBuffer key is a CFString, toll-free bridged to NSString.
        let key: &NSString = &*std::ptr::from_ref::<objc2_core_foundation::CFString>(
            kCVPixelBufferPixelFormatTypeKey,
        )
        .cast::<NSString>();
        let settings: Retained<NSDictionary<NSString, AnyObject>> =
            NSDictionary::from_slices(&[key], &[&*format as &AnyObject]);
        output.setVideoSettings(Some(&settings));
        output.setAlwaysDiscardsLateVideoFrames(true);
        output.setSampleBufferDelegate_queue(
            Some(ProtocolObject::from_ref(&*delegate)),
            Some(&queue),
        );
        if !session.canAddOutput(&output) {
            return Err("the capture session takes no video output".to_owned());
        }
        session.addOutput(&output);
        session.startRunning();
        Running {
            session,
            _output: output,
            _delegate: delegate,
            _queue: queue,
        }
    };

    let mut pipeline = Pipeline::new(options, screen);
    if let Some(threshold) = std::env::var(THRESHOLD_VAR)
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
    {
        pipeline.set_camera_threshold(threshold);
    }
    let shared = Arc::new(Shared {
        pipeline: Mutex::new(pipeline),
        queue: FrameQueue::new(),
    });
    let feed = Arc::clone(&shared);
    std::thread::Builder::new()
        .name("ios-camera-frames".into())
        .spawn(move || run_pipeline(backlog, feed))
        .map_err(|e| format!("the camera's frame pipeline did not start: {e}"))?;
    Ok(crate::frames::FrameStream::new(Box::new(CameraFeed {
        shared,
        _running: running,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> Candidate {
        Candidate {
            unique_id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn the_setting_comes_from_the_environment_and_defaults_to_auto() {
        assert_eq!(Mode::parse(None), Mode::Auto);
        assert_eq!(Mode::parse(Some("auto")), Mode::Auto);
        assert_eq!(Mode::parse(Some("whatever")), Mode::Auto);
        assert_eq!(Mode::parse(Some("CAMERA")), Mode::Camera);
        assert_eq!(Mode::parse(Some("screenshots")), Mode::Screenshots);
        assert_eq!(Mode::parse(Some("off")), Mode::Screenshots);
    }

    #[test]
    fn a_device_whose_id_holds_the_udid_is_the_phone_however_the_udid_is_written() {
        let found = [
            device("AAAA-1111", "Other"),
            device("SIM-UDID-001A2B3C", "Pixel"),
        ];
        assert_eq!(choose(&found, "sim-udid-001a2b3c", None), Ok(1));
        // Another phone's UDID matches neither, and two screens are listed.
        assert!(choose(&found, "SIM-UDID-FFFFFFFF", None).is_err());
    }

    #[test]
    fn a_random_id_is_told_by_the_name() {
        let found = [
            device("7B1F-3C", "Ann's iPhone"),
            device("22AA-9D", "Bao's iPhone"),
        ];
        assert_eq!(choose(&found, "00008110-X", Some("bao's iphone")), Ok(1));
        assert!(choose(&found, "00008110-X", Some("Chi's iPhone")).is_err());
    }

    #[test]
    fn two_devices_of_one_name_are_not_told_apart() {
        let found = [device("1", "iPhone"), device("2", "iPhone")];
        let why = choose(&found, "udid", Some("iPhone")).unwrap_err();
        assert!(why.contains("2 capture devices"), "{why}");
    }

    #[test]
    fn the_only_device_is_the_phone_only_when_its_name_is_not_known() {
        let one = [device("1", "Someone's iPhone")];
        assert_eq!(choose(&one, "udid", None), Ok(0));
        // A named phone that is not the one listed is another phone's screen.
        assert!(choose(&one, "udid", Some("My iPhone")).is_err());
        assert!(choose(&[], "udid", None).is_err());
        let two = [device("1", "A"), device("2", "B")];
        assert!(choose(&two, "udid", None).is_err());
    }
}
