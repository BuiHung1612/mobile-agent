//! `capabilities`: what each connected target supports, derived from its
//! class (what the code does per class) and, once attached, from what its
//! driver reports (the frame source). Nothing here probes a device; what the
//! code and its tests do not settle is `unknown`.

use serde_json::{Map, Value, json};

use super::{Outcome, discovery_warning, selection};
use crate::driver::{TargetClass, TargetInfo};
use crate::server::Daemon;
use crate::wire::{Request, Success};

fn cap(supported: &str, via: Option<&str>, note: Option<&str>) -> Value {
    json!({"supported": supported, "via": via, "note": note})
}

fn yes(via: Option<&str>, note: Option<&str>) -> Value {
    cap("yes", via, note)
}

const HIDE_NOTE: &str =
    "never sends Return; fails with keyboard_still_visible when the keyboard stays";
const UNEXERCISED: &str =
    "the command is the same on every class; it has been exercised on a Simulator only";

/// The capabilities of a target of `class`. `frames` is whether the
/// attached target has a frame source (`None` before it is attached) and
/// `driver` what its driver reports, as `status` gives it.
pub(super) fn of_class(
    class: TargetClass,
    frames: Option<bool>,
    driver: Option<&Map<String, Value>>,
) -> Value {
    let reported = |key: &str| driver.and_then(|d| d.get(key)).and_then(Value::as_str);
    let simulator = class == TargetClass::Simulator;
    let android = matches!(
        class,
        TargetClass::AndroidEmulator | TargetClass::AndroidDevice
    );
    // The Android and iPhone drivers name their source in `frames`; the
    // Simulator's frames are the display's.
    let source = reported("frames").or(simulator.then_some("display"));
    let frames = match frames {
        Some(true) => yes(source, None),
        Some(false) => cap("no", None, reported("frameError")),
        None => cap(
            "unknown",
            None,
            Some(
                "the frame source is chosen when the target attaches; any command with --device attaches it, then status names it",
            ),
        ),
    };
    let permission = if simulator {
        yes(
            Some("xcrun simctl privacy"),
            Some(
                "needs --device with the exact Simulator UDID and an app bundle id; the CLI runs it on a macOS host; which services work depends on the host's simctl (camera and notifications may be refused)",
            ),
        )
    } else {
        cap(
            "no",
            None,
            Some("permission supports iOS Simulators on macOS only"),
        )
    };
    // Not settled per target: the command is class-independent and has been
    // exercised by hand on a Simulator only, so it is `unknown` everywhere.
    let alert = cap(
        "unknown",
        None,
        Some(
            "needs a system dialog in the tree (refused with no_system_alert otherwise); not verified per target",
        ),
    );
    let keyboard_hide = if class == TargetClass::AndroidEmulator {
        yes(Some("Back"), Some(HIDE_NOTE))
    } else if simulator {
        yes(Some("Escape"), Some(HIDE_NOTE))
    } else {
        cap("unknown", Some("Escape"), Some(UNEXERCISED))
    };
    let text_entry = if simulator {
        yes(
            Some("paste"),
            Some(
                "replaces the pasteboard and can show iOS's paste banner; a text of at most 32 US-keyboard characters is typed as keys",
            ),
        )
    } else if android {
        yes(
            Some("set"),
            Some("the field's value is set directly, not pasted"),
        )
    } else {
        cap(
            "unknown",
            None,
            Some(
                "an iPhone may paste long or non-ASCII text through the clipboard; the method is not settled per device, a reply's `method` says",
            ),
        )
    };
    json!({
        "frames": frames,
        "permission": permission,
        "alert": alert,
        "keyboardHide": keyboard_hide,
        "textEntry": text_entry,
        "verifyEach": if simulator {
            yes(
                None,
                Some("needs a readable, unmasked field value before typing; refused with invalid_argument, nothing sent, otherwise"),
            )
        } else {
            cap("unknown", None, Some(UNEXERCISED))
        },
    })
}

pub(super) fn capabilities(daemon: &Daemon, request: &Request) -> Outcome {
    let selection = selection(request)?;
    let (rows, host, warning) = {
        let mut registry = daemon.registry();
        let listed: Vec<TargetInfo> = registry
            .targets(false)
            .into_iter()
            .filter(|t| selection.platform.is_none_or(|p| t.platform == p))
            .filter(|t| {
                selection
                    .device
                    .as_deref()
                    .is_none_or(|d| t.id == d || t.name == d)
            })
            .collect();
        let rows: Vec<_> = listed
            .into_iter()
            .map(|target| {
                let worker = registry.worker_status(&target.id).unwrap_or_default();
                let report = registry.worker_report(&target.id);
                (target, worker, report)
            })
            .collect();
        (
            rows,
            registry.doctor(),
            discovery_warning(registry.failures()),
        )
    };
    // Drivers answer without the registry held, as `status` has them.
    let targets: Vec<Value> = rows
        .into_iter()
        .map(|(target, worker, report)| {
            let data = report.map(|report| report.report().data);
            json!({
                "id": target.id,
                "platform": target.platform.id(),
                "class": target.class.id(),
                "name": target.name,
                "attached": worker.attached,
                "capabilities": of_class(target.class, worker.frames, data.as_ref()),
            })
        })
        .collect();
    Ok(Success::new(json!({"targets": targets, "host": host})).warn(warning))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supported(caps: &Value, name: &str) -> String {
        caps[name]["supported"].as_str().unwrap().to_owned()
    }

    #[test]
    fn permission_is_a_simulator_capability_only() {
        for (class, expected) in [
            (TargetClass::Simulator, "yes"),
            (TargetClass::AndroidEmulator, "no"),
            (TargetClass::AndroidDevice, "no"),
            (TargetClass::IosDevice, "no"),
        ] {
            assert_eq!(
                supported(&of_class(class, None, None), "permission"),
                expected,
                "{class:?}"
            );
        }
    }

    #[test]
    fn frames_are_unknown_before_the_attach_and_name_the_driver_s_source_after() {
        let before = of_class(TargetClass::AndroidDevice, None, None);
        assert_eq!(supported(&before, "frames"), "unknown");
        let mut driver = Map::new();
        driver.insert("frames".into(), "scrcpy video stream".into());
        let on = of_class(TargetClass::AndroidDevice, Some(true), Some(&driver));
        assert_eq!(on["frames"]["via"], "scrcpy video stream");
        let mut driver = Map::new();
        driver.insert("frameError".into(), "no jar".into());
        let off = of_class(TargetClass::AndroidDevice, Some(false), Some(&driver));
        assert_eq!(supported(&off, "frames"), "no");
        assert_eq!(off["frames"]["note"], "no jar");
        let sim = of_class(TargetClass::Simulator, Some(true), None);
        assert_eq!(sim["frames"]["via"], "display");
    }

    #[test]
    fn text_entry_is_pasted_on_a_simulator_set_on_android_and_unknown_on_an_iphone() {
        for (class, via) in [
            (TargetClass::Simulator, json!("paste")),
            (TargetClass::AndroidEmulator, json!("set")),
            (TargetClass::IosDevice, Value::Null),
        ] {
            assert_eq!(
                of_class(class, None, None)["textEntry"]["via"],
                via,
                "{class:?}"
            );
        }
    }

    #[test]
    fn what_no_test_settles_is_unknown() {
        let phone = of_class(TargetClass::IosDevice, None, None);
        assert_eq!(supported(&phone, "alert"), "unknown");
        assert_eq!(supported(&phone, "keyboardHide"), "unknown");
        assert_eq!(supported(&phone, "textEntry"), "unknown");
        assert_eq!(supported(&phone, "verifyEach"), "unknown");
        let device = of_class(TargetClass::AndroidDevice, None, None);
        assert_eq!(supported(&device, "keyboardHide"), "unknown");
        let sim = of_class(TargetClass::Simulator, None, None);
        assert_eq!(supported(&sim, "alert"), "unknown");
        assert_eq!(supported(&sim, "verifyEach"), "yes");
    }
}
