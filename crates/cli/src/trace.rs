use crate::{Settings, client::Reply};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

static START: OnceLock<Instant> = OnceLock::new();

/// Marks the process's start, for `process_ms`.
pub(crate) fn start() {
    START.get_or_init(Instant::now);
}

pub(crate) fn append(
    path: &Path,
    action: &str,
    settings: &Settings,
    elapsed: Duration,
    reply: &Reply,
) -> io::Result<()> {
    let text_action = matches!(action, "fill" | "type");
    let verified = reply.data["verified"] == true
        || matches!(reply.data["verified"].as_str(), Some("text" | "length"));
    let record = serde_json::json!({
        "ts_ms": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
        "command": action,
        "scope": "daemon_request",
        "device": settings.device,
        "elapsed_ms": elapsed.as_secs_f64() * 1000.0,
        // CLI wall time from the process's start to this record: argument
        // parsing, a daemon start and every earlier step of a batch included.
        "process_ms": START.get().map(|s| s.elapsed().as_secs_f64() * 1000.0),
        "label": settings.trace_label,
        "success": reply.success,
        "code": reply.code,
        "has_warning": reply.warning.is_some(),
        "verified": text_action.then_some(verified),
        "finding": if !reply.success { "request_failed" } else if text_action && !verified { "text_unverified" } else if reply.warning.is_some() { "warning_present" } else { "ok" },
    });
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(format!("{record}\n").as_bytes())
}
