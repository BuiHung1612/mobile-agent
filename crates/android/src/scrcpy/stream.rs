//! The video socket of scrcpy's server, version 4.x (`doc/develop.md`,
//! "Video and audio").
//!
//! After the dummy byte of a forwarded tunnel, the socket carries:
//!
//! - the codec id, a big-endian `u32`;
//! - a 12-byte session packet at the start and after each rotation: a word
//!   whose first bit is set, the video width and the video height, `u32`s;
//! - media packets, each a 12-byte header, a `u64` whose bits are
//!   `0`, config, key frame and a 61-bit PTS, then the payload's size as a
//!   `u32`, and the payload.
//!
//! The driver never decodes the video. A packet is the encoder's answer to a
//! frame the display posted, and with no repeat option set the encoder
//! answers nothing while the screen stands still, so a packet means the
//! screen changed. The payload is read and dropped.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};

/// `"h264"`, the codec the driver asks for.
pub const CODEC_H264: u32 = 0x6832_3634;

/// The largest payload believed: a 4K key frame at a poor bitrate is far
/// below it, so a larger size is a stream out of step.
const MAX_PACKET: u32 = 16 << 20;

const SESSION_FLAG: u8 = 0x80;
const CONFIG_FLAG: u8 = 0x40;
const KEY_FLAG: u8 = 0x20;

/// What the socket carried next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// A capture session began: the video's size, which a rotation changes.
    Session { width: u32, height: u32 },
    /// The encoder's parameter sets, not a frame.
    Config,
    /// An encoded frame: the screen changed.
    Frame { key: bool, size: u32 },
}

/// A stream that cannot go on.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The caller asked to stop.
    Stopped,
    /// The server closed the socket.
    Closed,
    /// The bytes do not follow the protocol.
    Protocol(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "the video socket failed: {e}"),
            Error::Stopped => f.write_str("the video stream was stopped"),
            Error::Closed => f.write_str("the server closed the video socket"),
            Error::Protocol(detail) => write!(f, "the video stream broke the protocol: {detail}"),
        }
    }
}

impl std::error::Error for Error {}

/// Reads items off a socket whose reads time out, so that `stop` is looked
/// at while the screen stands still and nothing arrives.
pub struct Reader<R> {
    from: R,
    scratch: Vec<u8>,
}

impl<R: Read> Reader<R> {
    pub fn new(from: R) -> Self {
        Self {
            from,
            scratch: vec![0; 8192],
        }
    }

    /// Fills `buf`, trying again after a timeout unless `stop` is raised.
    fn fill(&mut self, buf_len: usize, stop: &AtomicBool, scratch: bool) -> Result<(), Error> {
        let mut got = 0;
        while got < buf_len {
            if stop.load(Ordering::SeqCst) {
                return Err(Error::Stopped);
            }
            let want = (buf_len - got).min(self.scratch.len());
            let at = if scratch { 0 } else { got };
            match self.from.read(&mut self.scratch[at..at + want]) {
                Ok(0) => return Err(Error::Closed),
                Ok(n) => got += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(Error::Io(e)),
            }
        }
        Ok(())
    }

    /// The codec id the server opens the stream with.
    pub fn codec(&mut self, stop: &AtomicBool) -> Result<u32, Error> {
        self.fill(4, stop, false)?;
        Ok(u32::from_be_bytes(self.scratch[..4].try_into().unwrap()))
    }

    /// The next item; a frame's payload has been read and dropped.
    pub fn next(&mut self, stop: &AtomicBool) -> Result<Item, Error> {
        self.fill(12, stop, false)?;
        let header: [u8; 12] = self.scratch[..12].try_into().unwrap();
        if header[0] & SESSION_FLAG != 0 {
            return Ok(Item::Session {
                width: u32::from_be_bytes(header[4..8].try_into().unwrap()),
                height: u32::from_be_bytes(header[8..12].try_into().unwrap()),
            });
        }
        let size = u32::from_be_bytes(header[8..12].try_into().unwrap());
        if size > MAX_PACKET {
            return Err(Error::Protocol(format!("a packet of {size} bytes")));
        }
        let mut left = size as usize;
        while left > 0 {
            let n = left.min(self.scratch.len());
            self.fill(n, stop, true)?;
            left -= n;
        }
        Ok(if header[0] & CONFIG_FLAG != 0 {
            Item::Config
        } else {
            Item::Frame {
                key: header[0] & KEY_FLAG != 0,
                size,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn session(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x80, 0, 0, 0];
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes
    }

    fn media(flags: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![flags, 0, 0, 0, 0, 0, 0, 7];
        bytes.extend((payload.len() as u32).to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    fn reader(parts: &[Vec<u8>]) -> Reader<Cursor<Vec<u8>>> {
        Reader::new(Cursor::new(parts.concat()))
    }

    #[test]
    fn a_stream_reads_as_codec_session_config_then_frames() {
        let stop = AtomicBool::new(false);
        let mut r = reader(&[
            b"h264".to_vec(),
            session(324, 720),
            media(0x40, &[1; 24]),
            media(0x20, &vec![2; 20_000]),
            media(0x00, &[3; 5]),
        ]);
        assert_eq!(r.codec(&stop).unwrap(), CODEC_H264);
        assert_eq!(
            r.next(&stop).unwrap(),
            Item::Session {
                width: 324,
                height: 720
            }
        );
        assert_eq!(r.next(&stop).unwrap(), Item::Config);
        assert_eq!(
            r.next(&stop).unwrap(),
            Item::Frame {
                key: true,
                size: 20_000
            }
        );
        assert_eq!(
            r.next(&stop).unwrap(),
            Item::Frame {
                key: false,
                size: 5
            }
        );
        assert!(matches!(r.next(&stop), Err(Error::Closed)));
    }

    #[test]
    fn a_rotation_is_a_new_session_in_the_middle_of_the_stream() {
        let stop = AtomicBool::new(false);
        let mut r = reader(&[media(0, &[9]), session(720, 324), media(0, &[9])]);
        assert!(matches!(r.next(&stop).unwrap(), Item::Frame { .. }));
        assert_eq!(
            r.next(&stop).unwrap(),
            Item::Session {
                width: 720,
                height: 324
            }
        );
        assert!(matches!(r.next(&stop).unwrap(), Item::Frame { .. }));
    }

    #[test]
    fn a_size_far_past_any_frame_is_a_broken_stream() {
        let stop = AtomicBool::new(false);
        let mut header = vec![0, 0, 0, 0, 0, 0, 0, 0];
        header.extend(u32::MAX.to_be_bytes());
        let mut r = reader(&[header]);
        assert!(matches!(r.next(&stop), Err(Error::Protocol(_))));
    }

    #[test]
    fn a_truncated_packet_is_a_closed_socket() {
        let stop = AtomicBool::new(false);
        let mut cut = media(0, &[1; 100]);
        cut.truncate(50);
        let mut r = reader(&[cut]);
        assert!(matches!(r.next(&stop), Err(Error::Closed)));
    }

    /// A reader that times out before and between its bytes, as a socket
    /// does while the screen stands still.
    struct Slow(Vec<Option<u8>>);

    impl Read for Slow {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.pop() {
                Some(Some(b)) => {
                    buf[0] = b;
                    Ok(1)
                }
                Some(None) => Err(io::ErrorKind::TimedOut.into()),
                None => Ok(0),
            }
        }
    }

    #[test]
    fn timeouts_inside_a_packet_lose_no_bytes() {
        let stop = AtomicBool::new(false);
        let bytes = [session(10, 20), media(0, &[5, 5])].concat();
        let mut script: Vec<Option<u8>> = Vec::new();
        for b in bytes {
            script.push(None);
            script.push(Some(b));
        }
        script.reverse();
        let mut r = Reader::new(Slow(script));
        assert_eq!(
            r.next(&stop).unwrap(),
            Item::Session {
                width: 10,
                height: 20
            }
        );
        assert!(matches!(
            r.next(&stop).unwrap(),
            Item::Frame { size: 2, .. }
        ));
    }

    #[test]
    fn a_raised_stop_ends_a_wait_that_has_nothing_to_read() {
        let stop = AtomicBool::new(true);
        let mut r = Reader::new(Slow(vec![None; 4]));
        assert!(matches!(r.next(&stop), Err(Error::Stopped)));
    }
}
