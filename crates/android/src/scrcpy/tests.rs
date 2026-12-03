use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;

use super::*;

#[test]
fn the_version_is_read_from_the_servers_refusal() {
    let output = "[server] ERROR: The server version (4.1) does not match the client (0)\n\
                  java.lang.IllegalArgumentException: The server version (4.1) does not match the client (0)\n";
    assert_eq!(version_from_mismatch(output).as_deref(), Some("4.1"));
    assert_eq!(
        version_from_mismatch("The server version (3.3.4-beta1) does").as_deref(),
        Some("3.3.4-beta1")
    );
}

#[test]
fn what_is_not_a_refusal_gives_no_version() {
    assert_eq!(version_from_mismatch(""), None);
    assert_eq!(version_from_mismatch("app_process: not found"), None);
    assert_eq!(version_from_mismatch("The server version () does"), None);
    // A version must not smuggle shell syntax into the command that uses it.
    assert_eq!(
        version_from_mismatch("The server version (4.1; rm -rf /) does"),
        None
    );
}

#[test]
fn the_command_runs_video_only_on_a_socket_named_for_its_launch() {
    let command = server_command("/data/local/tmp/j.jar", "4.1", 0xabc);
    assert!(command.starts_with(
        "CLASSPATH=/data/local/tmp/j.jar app_process / com.genymobile.scrcpy.Server 4.1 "
    ));
    for want in [
        "scid=00000abc",
        "audio=false",
        "control=false",
        "tunnel_forward=true",
        "send_dummy_byte=true",
        "send_device_meta=false",
        "video_codec=h264",
    ] {
        assert!(command.contains(want), "{want} in {command}");
    }
}

#[test]
fn the_setting_comes_from_the_environment() {
    assert_eq!(Choice::from_vars(None, None), Choice::Auto);
    assert_eq!(Choice::from_vars(Some("auto"), None), Choice::Auto);
    assert_eq!(Choice::from_vars(Some("OFF"), None), Choice::Off);
    // Off wins over a jar that is named.
    assert_eq!(
        Choice::from_vars(Some("off"), Some("/x.jar".into())),
        Choice::Off
    );
    assert_eq!(
        Choice::from_vars(None, Some("/x.jar".into())),
        Choice::Jar("/x.jar".into())
    );
    assert_eq!(Choice::from_vars(None, Some("".into())), Choice::Auto);
}

#[test]
fn off_and_a_missing_jar_give_no_jar() {
    assert_eq!(Choice::Off.jar(), None);
    assert_eq!(Choice::Jar("/no/such/scrcpy-server".into()).jar(), None);
    let here = PathBuf::from(file!());
    let _ = here; // `file!` is relative to the workspace, which tests do not run in.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert_eq!(Choice::Jar(manifest.clone()).jar(), Some(manifest));
}

#[test]
fn the_jar_goes_by_its_size() {
    assert_eq!(
        remote_jar(733_706),
        "/data/local/tmp/mobile-agent-scrcpy-733706.jar"
    );
}

/// A server that sends `bytes` to the first client and closes.
fn serve(bytes: Vec<u8>) -> TcpStream {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        client.write_all(&bytes).unwrap();
        // Leaves the socket open a moment, as a server does while the screen stands still.
        std::thread::sleep(Duration::from_millis(300));
    });
    let socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    socket
}

fn link() -> Link {
    Link {
        shared: Arc::new(Shared {
            latest: Mutex::new(None),
            received: AtomicU64::new(0),
            error: Mutex::new(None),
            start: Mutex::new(Start::Pending),
            started: Condvar::new(),
        }),
    }
}

fn session(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x80, 0, 0, 0];
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes
}

fn media(flags: u8, len: u32) -> Vec<u8> {
    let mut bytes = vec![flags, 0, 0, 0, 0, 0, 0, 1];
    bytes.extend(len.to_be_bytes());
    bytes.extend(vec![0; len as usize]);
    bytes
}

#[test]
fn sessions_and_frames_become_changed_frames_and_config_does_not() {
    let stream = [
        b"h264".to_vec(),
        session(324, 720),
        media(0x40, 24),
        media(0x20, 900),
        media(0x00, 12),
        session(720, 324),
        media(0x00, 12),
    ]
    .concat();
    let link = link();
    let (items, seen) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let mut seq = 0;
    let ended = pump(Reader::new(serve(stream)), &link, &mut seq, &items, &stop);
    assert!(matches!(ended, Err(Error::Closed)), "{ended:?}");
    let metas: Vec<FrameMeta> = seen
        .try_iter()
        .map(|t| match t.item {
            StreamItem::Frame(meta) => meta,
            other => panic!("{other:?}"),
        })
        .collect();
    // The session, two frames, the rotation, a frame: not the config packet.
    assert_eq!(metas.len(), 5);
    assert_eq!(
        metas.iter().map(|m| m.seq).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    assert_eq!((metas[0].width, metas[0].height), (324, 720));
    assert_eq!((metas[4].width, metas[4].height), (720, 324));
    // Every frame differs from the one before it, or settle would see calm.
    for pair in metas.windows(2) {
        assert_ne!(pair[0].hash, pair[1].hash);
    }
    assert!(link.wait_ready(Duration::ZERO));
    assert_eq!(link.latest(), Some(metas[4]));
    assert_eq!(link.received(), 5);
}

#[test]
fn a_codec_other_than_h264_is_refused() {
    let link = link();
    let (items, _seen) = mpsc::channel();
    let mut seq = 0;
    let ended = pump(
        Reader::new(serve(b"h265".to_vec())),
        &link,
        &mut seq,
        &items,
        &AtomicBool::new(false),
    );
    assert!(matches!(ended, Err(Error::Protocol(_))), "{ended:?}");
}

#[test]
fn a_frame_before_any_session_is_a_broken_stream() {
    let link = link();
    let (items, _seen) = mpsc::channel();
    let mut seq = 0;
    let stream = [b"h264".to_vec(), media(0, 4)].concat();
    let ended = pump(
        Reader::new(serve(stream)),
        &link,
        &mut seq,
        &items,
        &AtomicBool::new(false),
    );
    assert!(matches!(ended, Err(Error::Protocol(_))), "{ended:?}");
}

#[test]
fn the_pump_ends_when_nothing_reads_its_items() {
    let link = link();
    let (items, seen) = mpsc::channel();
    drop(seen);
    let mut seq = 0;
    let stream = [b"h264".to_vec(), session(10, 10)].concat();
    let ended = pump(
        Reader::new(serve(stream)),
        &link,
        &mut seq,
        &items,
        &AtomicBool::new(false),
    );
    assert!(matches!(ended, Err(Error::Stopped)), "{ended:?}");
}

#[test]
fn a_start_that_has_not_answered_is_not_ready() {
    let link = link();
    assert!(!link.wait_ready(Duration::from_millis(10)));
    link.shared.set_start(Start::Failed("no".into()));
    assert!(!link.wait_ready(Duration::from_millis(10)));
}
