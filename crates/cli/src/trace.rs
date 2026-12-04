use crate::{Settings, client::Reply};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) fn append(
    path: &Path,
    action: &str,
    settings: &Settings,
    elapsed: Duration,
    reply: &Reply,
) -> io::Result<()> {
    let record = serde_json::json!({
        "ts_ms": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
        "command": action,
        "scope": "daemon_request",
        "device": settings.device,
        "elapsed_ms": elapsed.as_secs_f64() * 1000.0,
        "success": reply.success,
        "code": reply.code,
        "finding": if reply.success { "ok" } else { "request_failed" },
    });
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    writeln!(file, "{record}")
}
