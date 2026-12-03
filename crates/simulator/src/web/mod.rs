//! A web page's text through the Simulator's Web Inspector (`webinspectord`).
//!
//! Safari's web content is not in the accessibility tree the reader sends, so
//! a page's text was read from a screenshot. `webinspectord` serves the
//! remote inspector protocol that Safari's Develop menu and
//! `ios-webkit-debug-proxy` speak, on a unix socket the Simulator's launchd
//! names in `RWI_LISTEN_SOCKET`:
//!
//! - messages are a `u32` length, big endian, and a binary plist
//!   `{__selector, __argument}`;
//! - `_rpc_reportIdentifier:` names the connection and brings back the
//!   running applications and the pages each lists (`WIRListingKey`);
//! - `_rpc_forwardSocketSetup:` attaches to a page, and
//!   `_rpc_forwardSocketData:` carries the page's JSON protocol, which
//!   WebKit since iOS 12 multiplexes through its `Target` domain: a command
//!   goes in `Target.sendMessageToTarget` to the `page-N` target the setup
//!   announced, and its answer comes back in `Target.dispatchMessageFromTarget`.
//!
//! The page that is shown is the one whose `document.visibilityState` is
//! `visible`; a Safari with several tabs lists them all. Verified on an iOS
//! 26.5 Simulator against Safari and `example.com`.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use plist::Value;
use serde_json::{Value as Json, json};

use crate::error::{Error, Result};

/// The most characters of a page's text that are returned.
pub const MAX_TEXT: usize = 200_000;

/// How many pages are asked whether they are the one in front.
const MAX_PAGES: usize = 12;

/// How long the listings are collected after the connection is named: the
/// inspector sends each application's as it comes.
const LISTINGS_QUIET: Duration = Duration::from_millis(350);

/// A page of the Simulator's web content, as an application lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// The application's inspector identifier, such as `PID:40028`.
    pub app: String,
    pub page: u64,
    pub url: String,
    pub title: String,
}

/// The text of the page in front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageText {
    pub app: String,
    pub url: String,
    pub title: String,
    pub text: String,
    /// Whether the text was cut at [`MAX_TEXT`] characters.
    pub truncated: bool,
    /// How many pages the inspector listed.
    pub pages: usize,
}

fn fail(what: &str, reason: impl std::fmt::Display) -> Error {
    Error::Io {
        what: what.to_owned(),
        reason: reason.to_string(),
    }
}

/// One framed message to or from `webinspectord`.
pub(crate) struct Wire<S> {
    stream: S,
}

impl<S: Read + Write> Wire<S> {
    pub(crate) fn new(stream: S) -> Wire<S> {
        Wire { stream }
    }

    pub(crate) fn send(&mut self, selector: &str, argument: Value) -> Result<()> {
        let mut message = plist::Dictionary::new();
        message.insert("__selector".into(), Value::String(selector.to_owned()));
        message.insert("__argument".into(), argument);
        let mut body = Vec::new();
        plist::to_writer_binary(&mut body, &Value::Dictionary(message))
            .map_err(|e| fail("encoding an inspector message", e))?;
        let mut framed = (body.len() as u32).to_be_bytes().to_vec();
        framed.extend(body);
        self.stream
            .write_all(&framed)
            .map_err(|e| fail("writing to webinspectord", e))
    }

    /// The next message: its selector and argument; `None` on a read that
    /// timed out before the first byte.
    pub(crate) fn receive(&mut self) -> Result<Option<(String, plist::Dictionary)>> {
        let mut length = [0u8; 4];
        match self.stream.read(&mut length[..1]) {
            Ok(0) => return Err(fail("reading from webinspectord", "the socket closed")),
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(fail("reading from webinspectord", e)),
        }
        self.stream
            .read_exact(&mut length[1..])
            .map_err(|e| fail("reading from webinspectord", e))?;
        let size = u32::from_be_bytes(length) as usize;
        if size > 64 << 20 {
            return Err(fail(
                "reading from webinspectord",
                format!("a message of {size} bytes"),
            ));
        }
        let mut body = vec![0u8; size];
        self.stream
            .read_exact(&mut body)
            .map_err(|e| fail("reading from webinspectord", e))?;
        let value = Value::from_reader(std::io::Cursor::new(body))
            .map_err(|e| fail("decoding an inspector message", e))?;
        let mut message = value
            .into_dictionary()
            .ok_or_else(|| fail("decoding an inspector message", "not a dictionary"))?;
        let selector = message
            .remove("__selector")
            .and_then(Value::into_string)
            .ok_or_else(|| fail("decoding an inspector message", "no selector"))?;
        let argument = message
            .remove("__argument")
            .and_then(Value::into_dictionary)
            .unwrap_or_default();
        Ok(Some((selector, argument)))
    }
}

/// The pages in an `_rpc_applicationSentListing:` argument.
pub(crate) fn listing(argument: &plist::Dictionary) -> Vec<Listed> {
    let Some(app) = argument
        .get("WIRApplicationIdentifierKey")
        .and_then(Value::as_string)
    else {
        return Vec::new();
    };
    let Some(pages) = argument.get("WIRListingKey").and_then(Value::as_dictionary) else {
        return Vec::new();
    };
    let mut listed: Vec<Listed> = pages
        .values()
        .filter_map(Value::as_dictionary)
        .filter(|page| page.get("WIRTypeKey").and_then(Value::as_string) == Some("WIRTypeWebPage"))
        .filter_map(|page| {
            let text = |key: &str| {
                page.get(key)
                    .and_then(Value::as_string)
                    .unwrap_or_default()
                    .to_owned()
            };
            Some(Listed {
                app: app.to_owned(),
                page: page.get("WIRPageIdentifierKey")?.as_unsigned_integer()?,
                url: text("WIRURLKey"),
                title: text("WIRTitleKey"),
            })
        })
        .collect();
    listed.sort_by_key(|page| page.page);
    listed
}

/// The expression each page is asked, whose answer is one JSON string.
const PROBE: &str = "JSON.stringify({v: document.visibilityState, u: location.href, \
                     t: document.title, x: document.body ? document.body.innerText : ''})";

/// What a page answered to [`PROBE`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Probe {
    pub visible: bool,
    pub url: String,
    pub title: String,
    pub text: String,
}

/// The `Runtime.evaluate` answer to [`PROBE`], from the JSON a target sent.
pub(crate) fn probe_of(answer: &Json) -> Option<Probe> {
    let value = answer
        .get("result")?
        .get("result")?
        .get("value")?
        .as_str()?;
    let probe: Json = serde_json::from_str(value).ok()?;
    let text = |key: &str| probe.get(key).and_then(Json::as_str).unwrap_or_default();
    Some(Probe {
        visible: text("v") == "visible",
        url: text("u").to_owned(),
        title: text("t").to_owned(),
        text: text("x").to_owned(),
    })
}

/// The page ids of a target announcement, `Target.targetCreated`.
pub(crate) fn created_page_target(message: &Json) -> Option<String> {
    (message.get("method")?.as_str()? == "Target.targetCreated").then_some(())?;
    let info = message.get("params")?.get("targetInfo")?;
    (info.get("type")?.as_str()? == "page").then_some(())?;
    Some(info.get("targetId")?.as_str()?.to_owned())
}

fn key(selector: &str, connection: &str, page: &Listed, sender: &str) -> plist::Dictionary {
    let _ = selector;
    let mut argument = plist::Dictionary::new();
    argument.insert(
        "WIRConnectionIdentifierKey".into(),
        Value::String(connection.to_owned()),
    );
    argument.insert(
        "WIRApplicationIdentifierKey".into(),
        Value::String(page.app.clone()),
    );
    argument.insert(
        "WIRPageIdentifierKey".into(),
        Value::Integer(page.page.into()),
    );
    argument.insert("WIRSenderKey".into(), Value::String(sender.to_owned()));
    argument
}

/// An identifier that no other connection of the machine uses.
fn unique_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let pid = std::process::id();
    format!(
        "{:08X}-{:04X}-4{:03X}-8{:03X}-{:012X}",
        (nanos >> 32) as u32,
        (nanos >> 16) as u16,
        (nanos & 0xfff) as u16,
        (pid & 0xfff) as u16,
        nanos & 0xffff_ffff_ffff
    )
}

/// The text of the page in front, through the inspector on `socket`.
pub fn read_page(socket: &Path, within: Duration) -> Result<PageText> {
    let stream = UnixStream::connect(socket).map_err(|e| {
        fail(
            "connecting to webinspectord",
            format!("{}: {e}", socket.display()),
        )
    })?;
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|e| fail("connecting to webinspectord", e))?;
    read_page_on(&mut Wire::new(stream), within)
}

pub(crate) fn read_page_on<S: Read + Write>(
    wire: &mut Wire<S>,
    within: Duration,
) -> Result<PageText> {
    let deadline = Instant::now() + within;
    let connection = unique_id();
    let sender = unique_id();
    let mut argument = plist::Dictionary::new();
    argument.insert(
        "WIRConnectionIdentifierKey".into(),
        Value::String(connection.clone()),
    );
    wire.send("_rpc_reportIdentifier:", Value::Dictionary(argument))?;

    // The listings come as the applications answer; the collection ends once
    // none came for a quiet moment after at least one page was listed.
    let mut pages: Vec<Listed> = Vec::new();
    let mut last = Instant::now();
    loop {
        match wire.receive()? {
            Some((selector, argument)) => {
                if selector == "_rpc_applicationSentListing:" {
                    let listed = listing(&argument);
                    if !listed.is_empty() {
                        pages.retain(|page| page.app != listed[0].app);
                        pages.extend(listed);
                    }
                    last = Instant::now();
                }
            }
            None => {
                if (!pages.is_empty() && last.elapsed() > LISTINGS_QUIET)
                    || Instant::now() > deadline
                {
                    break;
                }
            }
        }
    }
    if pages.is_empty() {
        return Err(Error::NotFound {
            target: "a web page the Simulator's Web Inspector lists (is Safari, or an app with an inspectable web view, in front?)".into(),
        });
    }
    let total = pages.len();
    for page in pages.iter().take(MAX_PAGES) {
        if Instant::now() > deadline {
            break;
        }
        if let Some(probe) = ask(wire, &connection, &sender, page, deadline)?
            && probe.visible
        {
            let mut text = probe.text;
            let truncated = text.chars().count() > MAX_TEXT;
            if truncated {
                text = text.chars().take(MAX_TEXT).collect();
            }
            return Ok(PageText {
                app: page.app.clone(),
                url: probe.url,
                title: probe.title,
                text,
                truncated,
                pages: total,
            });
        }
    }
    Err(Error::NotFound {
        target: format!("a visible web page among the {total} the Web Inspector lists"),
    })
}

/// Attaches to `page`, asks it [`PROBE`] and returns the answer; `None` when
/// it did not answer before `deadline`.
fn ask<S: Read + Write>(
    wire: &mut Wire<S>,
    connection: &str,
    sender: &str,
    page: &Listed,
    deadline: Instant,
) -> Result<Option<Probe>> {
    let mut setup = key("_rpc_forwardSocketSetup:", connection, page, sender);
    setup.insert("WIRAutomaticallyPause".into(), Value::Boolean(false));
    wire.send("_rpc_forwardSocketSetup:", Value::Dictionary(setup))?;

    let mut target: Option<String> = None;
    let mut sent = false;
    while Instant::now() < deadline {
        let Some((selector, argument)) = wire.receive()? else {
            continue;
        };
        if selector != "_rpc_applicationSentData:" {
            continue;
        }
        let Some(data) = argument.get("WIRMessageDataKey").and_then(Value::as_data) else {
            continue;
        };
        let Ok(message) = serde_json::from_slice::<Json>(data) else {
            continue;
        };
        if target.is_none() {
            target = created_page_target(&message);
        }
        if let Some(target) = &target {
            if !sent {
                let command = json!({
                    "id": 1,
                    "method": "Runtime.evaluate",
                    "params": {"expression": PROBE, "returnByValue": true},
                });
                let envelope = json!({
                    "id": 2,
                    "method": "Target.sendMessageToTarget",
                    "params": {"targetId": target, "message": command.to_string()},
                });
                let mut data = key("_rpc_forwardSocketData:", connection, page, sender);
                data.insert(
                    "WIRSocketDataKey".into(),
                    Value::Data(envelope.to_string().into_bytes()),
                );
                wire.send("_rpc_forwardSocketData:", Value::Dictionary(data))?;
                sent = true;
            }
            if message.get("method").and_then(Json::as_str)
                == Some("Target.dispatchMessageFromTarget")
                && let Some(inner) = message
                    .get("params")
                    .and_then(|p| p.get("message"))
                    .and_then(Json::as_str)
                && let Ok(answer) = serde_json::from_str::<Json>(inner)
                && answer.get("id").and_then(Json::as_u64) == Some(1)
            {
                return Ok(probe_of(&answer));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
