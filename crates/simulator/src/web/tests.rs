use std::os::unix::net::UnixStream;
use std::thread;

use super::*;

fn dict(pairs: Vec<(&str, Value)>) -> Value {
    let mut d = plist::Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.to_owned(), v);
    }
    Value::Dictionary(d)
}

fn page(id: u64, url: &str, title: &str, kind: &str) -> (String, Value) {
    (
        id.to_string(),
        dict(vec![
            ("WIRTypeKey", Value::String(kind.into())),
            ("WIRPageIdentifierKey", Value::Integer(id.into())),
            ("WIRURLKey", Value::String(url.into())),
            ("WIRTitleKey", Value::String(title.into())),
        ]),
    )
}

fn listing_of(app: &str, pages: Vec<(String, Value)>) -> Value {
    let mut listed = plist::Dictionary::new();
    for (k, v) in pages {
        listed.insert(k, v);
    }
    dict(vec![
        ("WIRApplicationIdentifierKey", Value::String(app.into())),
        ("WIRListingKey", Value::Dictionary(listed)),
    ])
}

fn data_message(json: Json) -> Value {
    dict(vec![(
        "WIRMessageDataKey",
        Value::Data(json.to_string().into_bytes()),
    )])
}

/// An inspector with Safari's two tabs, the second one in front. Each page
/// announces a `page-N` target when attached and answers the probe sent to it.
fn inspector(mut wire: Wire<UnixStream>) {
    let tabs = [
        (
            1,
            "https://hidden.example/",
            "Hidden",
            "hidden",
            "not shown",
        ),
        (
            2,
            "https://example.com/",
            "Example Domain",
            "visible",
            "Hello\nworld",
        ),
    ];
    serve(&mut wire, &tabs);
}

fn serve(wire: &mut Wire<UnixStream>, tabs: &[(u64, &str, &str, &str, &str)]) {
    loop {
        let Ok(received) = wire.receive() else { return };
        let Some((selector, argument)) = received else {
            continue;
        };
        match selector.as_str() {
            "_rpc_reportIdentifier:" => {
                wire.send(
                    "_rpc_applicationSentListing:",
                    listing_of(
                        "PID:7",
                        tabs.iter()
                            .map(|t| page(t.0, t.1, t.2, "WIRTypeWebPage"))
                            .collect(),
                    ),
                )
                .unwrap();
                // An app with no pages, and a non-page entry, are not tabs.
                wire.send(
                    "_rpc_applicationSentListing:",
                    listing_of("PID:9", Vec::new()),
                )
                .unwrap();
            }
            "_rpc_forwardSocketSetup:" => {
                let id = argument["WIRPageIdentifierKey"]
                    .as_unsigned_integer()
                    .unwrap();
                wire.send(
                    "_rpc_applicationSentData:",
                    data_message(json!({"method": "Target.targetCreated", "params":
                        {"targetInfo": {"targetId": format!("page-{id}"), "type": "page"}}})),
                )
                .unwrap();
            }
            "_rpc_forwardSocketData:" => {
                let id = argument["WIRPageIdentifierKey"]
                    .as_unsigned_integer()
                    .unwrap();
                let tab = tabs.iter().find(|t| t.0 == id).unwrap();
                let data = argument["WIRSocketDataKey"].as_data().unwrap();
                let envelope: Json = serde_json::from_slice(data).unwrap();
                assert_eq!(envelope["method"], "Target.sendMessageToTarget");
                assert_eq!(envelope["params"]["targetId"], format!("page-{id}"));
                let command: Json =
                    serde_json::from_str(envelope["params"]["message"].as_str().unwrap()).unwrap();
                assert_eq!(command["method"], "Runtime.evaluate");
                let value = json!({"v": tab.3, "u": tab.1, "t": tab.2, "x": tab.4}).to_string();
                let answer = json!({"id": command["id"], "result":
                    {"result": {"type": "string", "value": value}}});
                wire.send(
                    "_rpc_applicationSentData:",
                    data_message(json!({"method": "Target.dispatchMessageFromTarget",
                        "params": {"targetId": format!("page-{id}"), "message": answer.to_string()}})),
                )
                .unwrap();
            }
            _ => {}
        }
    }
}

fn connected() -> Wire<UnixStream> {
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    theirs
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let serving = Wire::new(theirs);
    thread::spawn(move || inspector(serving));
    Wire::new(ours)
}

#[test]
fn the_page_in_front_is_read_among_the_tabs() {
    let mut wire = connected();
    let text = read_page_on(&mut wire, Duration::from_secs(5)).expect("a page");
    assert_eq!(text.app, "PID:7");
    assert_eq!(text.url, "https://example.com/");
    assert_eq!(text.title, "Example Domain");
    assert_eq!(text.text, "Hello\nworld");
    assert_eq!(text.pages, 2);
    assert!(!text.truncated);
}

#[test]
fn a_listing_keeps_web_pages_in_order_and_nothing_else() {
    let argument = listing_of(
        "PID:1",
        vec![
            page(3, "u3", "t3", "WIRTypeWebPage"),
            page(1, "u1", "t1", "WIRTypeWebPage"),
            page(2, "u2", "t2", "WIRTypeJavaScript"),
        ],
    );
    let listed = listing(argument.as_dictionary().unwrap());
    assert_eq!(
        listed
            .iter()
            .map(|p| (p.page, p.url.as_str()))
            .collect::<Vec<_>>(),
        [(1, "u1"), (3, "u3")]
    );
    assert!(listing(&plist::Dictionary::new()).is_empty());
}

#[test]
fn a_probe_answer_reads_its_four_fields_and_a_wrong_one_none() {
    let value = json!({"v": "visible", "u": "https://a/", "t": "A", "x": "body"}).to_string();
    let answer = json!({"id": 1, "result": {"result": {"type": "string", "value": value}}});
    assert_eq!(
        probe_of(&answer),
        Some(Probe {
            visible: true,
            url: "https://a/".into(),
            title: "A".into(),
            text: "body".into()
        })
    );
    assert_eq!(probe_of(&json!({"id": 1, "error": {"code": -1}})), None);
    let hidden = json!({"v": "hidden"}).to_string();
    let answer = json!({"result": {"result": {"value": hidden}}});
    assert!(!probe_of(&answer).unwrap().visible);
}

#[test]
fn only_a_page_target_announcement_names_a_target() {
    let page = json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "page-3", "type": "page"}}});
    let frame = json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": "frame-1", "type": "frame"}}});
    assert_eq!(created_page_target(&page).as_deref(), Some("page-3"));
    assert_eq!(created_page_target(&frame), None);
    assert_eq!(created_page_target(&json!({"method": "Other"})), None);
}

#[test]
fn an_inspector_that_lists_nothing_is_no_page() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    drop(theirs);
    // The peer is gone: reading fails rather than waiting for a listing.
    let error = read_page_on(&mut Wire::new(ours), Duration::from_millis(300)).unwrap_err();
    assert!(
        matches!(error, Error::Io { .. } | Error::NotFound { .. }),
        "{error}"
    );
}

/// Against the Simulator a developer has booted: `MOBILE_AGENT_WEB_SOCKET`
/// names its `RWI_LISTEN_SOCKET` and Safari shows a page.
#[test]
#[ignore = "needs a booted Simulator with Safari open; set MOBILE_AGENT_WEB_SOCKET"]
fn a_booted_simulators_safari_is_read() {
    let socket = std::env::var("MOBILE_AGENT_WEB_SOCKET").expect("MOBILE_AGENT_WEB_SOCKET");
    let text = read_page(Path::new(&socket), Duration::from_secs(10)).expect("a page");
    assert!(!text.url.is_empty(), "{text:?}");
    eprintln!("{} | {} | {} chars", text.url, text.title, text.text.len());
}
