//! `device connect` and `device pair`: the adb server's `host:connect:` and
//! `host:pair:` services, asked on this host. They are not daemon commands:
//! they change which devices the adb server knows, and they never start a
//! server, since a server inherits the Local Network permission of the app
//! that starts it.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use crate::client::{Failure, Reply};

const ADB_PORT: u16 = 5037;

const LOCAL_NETWORK: &str = "macOS blocks the adb server from the local network when the \
app that started it has no Local Network permission (System Settings > Privacy & Security > \
Local Network), and answers No route to host. Allow your terminal app there, run `adb \
kill-server`, then repeat this from that terminal. A server an agent or another app started \
first keeps that app's permission.";

/// What to do about a refused connection, or `None` when it is something else.
fn hint(message: &str, macos: bool) -> Option<&'static str> {
    (macos && message.contains("No route to host")).then_some(LOCAL_NETWORK)
}

/// Sends one service to the adb server and returns its message.
fn ask(service: &str) -> Result<String, String> {
    let port = std::env::var("ANDROID_ADB_SERVER_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(ADB_PORT);
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500)).map_err(|e| {
        format!("no adb server answers on port {port} ({e}); start one with `adb start-server` from a terminal app that may use the local network")
    })?;
    // pairing and connecting wait on the network
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let request = format!("{:04x}{service}", service.len());
    stream
        .write_all(request.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut head = [0u8; 8];
    stream.read_exact(&mut head).map_err(|e| e.to_string())?;
    let len =
        usize::from_str_radix(&String::from_utf8_lossy(&head[4..]), 16).map_err(|e| e.to_string());
    let mut body = Vec::new();
    if &head[..4] == b"OKAY" {
        body.resize(len?, 0);
    } else {
        // FAIL carries its text the same way
        body.resize(len.unwrap_or(0), 0);
    }
    stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&body).trim().to_owned();
    if &head[..4] == b"OKAY" {
        Ok(text)
    } else {
        Err(text)
    }
}

fn failed(code: &str, message: &str) -> Reply {
    let message = match hint(message, cfg!(target_os = "macos")) {
        Some(hint) => format!("{message}. {hint}"),
        None => message.to_owned(),
    };
    Reply::failed(Failure::new(code, message))
}

fn address(text: &str) -> Result<SocketAddr, Reply> {
    text.parse().map_err(|_| {
        Reply::failed(Failure::new(
            "invalid_argument",
            format!("{text:?} is not HOST:PORT with an IP address, such as 192.168.1.20:37099"),
        ))
    })
}

pub(crate) fn connect(text: &str) -> Reply {
    let address = match address(text) {
        Ok(address) => address,
        Err(reply) => return reply,
    };
    match ask(&format!("host:connect:{address}")) {
        Ok(message)
            if message.starts_with("connected to") || message.starts_with("already connected") =>
        {
            done(serde_json::json!({"address": address.to_string(), "message": message}))
        }
        Ok(message) | Err(message) => failed("adb_connect_failed", &message),
    }
}

pub(crate) fn pair(text: &str, code: &str) -> Reply {
    let address = match address(text) {
        Ok(address) => address,
        Err(reply) => return reply,
    };
    if code.is_empty() || !code.bytes().all(|b| b.is_ascii_digit()) {
        return failed(
            "invalid_argument",
            "the pairing code is the six digits the phone shows",
        );
    }
    match ask(&format!("host:pair:{code}:{address}")) {
        Ok(message) if message.starts_with("Successfully paired") => {
            done(serde_json::json!({"address": address.to_string(), "message": message}))
        }
        Ok(message) | Err(message) => failed("adb_pair_failed", &message),
    }
}

fn done(data: serde_json::Value) -> Reply {
    Reply {
        success: true,
        data,
        error: None,
        code: None,
        warning: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refused_route_on_macos_gets_the_local_network_hint() {
        let refused = "failed to connect to '192.168.1.9:4000': No route to host";
        assert!(hint(refused, true).is_some());
        assert!(hint(refused, false).is_none());
        assert!(hint("failed to connect: Connection refused", true).is_none());
    }

    #[test]
    fn an_address_must_be_an_ip_and_port_and_a_code_digits() {
        assert!(address("192.168.1.9:4000").is_ok());
        assert!(address("phone.local:4000").is_err());
        assert!(address("192.168.1.9:4000:host:kill-server").is_err());
        assert!(!pair("192.168.1.9:4000", "12 34").success);
    }
}
