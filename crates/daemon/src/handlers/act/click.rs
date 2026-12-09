use super::*;

/// How long a click holds a switch on a Simulator (real-app-fixes, design
/// D6): in spike S14 a plain tap, its up within 0.1 ms of its down, flipped
/// neither UIKit's Bold Text switch nor SwiftUI's Animate toggle, a UISwitch
/// underneath, 0 times in 10 each, while holds of 40, 80 and 150 ms flipped
/// both 10 times in 10; 40 ms is the shortest measured.
pub(super) const SWITCH_HOLD: Duration = Duration::from_millis(40);

/// The control a click on `element` presses on a Simulator
/// (real-app-fixes, design D6): that of the switch `element` stands for
/// ([`aim::switch_of`]), the first switch the full listing lists below it,
/// or the switch itself. `None` when `element` stands for no switch. In
/// spike S14 taps at the centre of Settings' labelled Bold Text switch, 330
/// points wide, landed on its label and flipped it 0 times in 40 at any
/// hold, while the 63-point control inside it flipped 30 times in 30 with a
/// hold.
pub(super) fn switch_control(
    target: &mut Attached,
    element: &Element,
) -> Result<Option<Element>, Failure> {
    Ok(aim::switch_of(target, element)?.map(|switch| switch.control().clone()))
}

/// Taps the element the request names, or a point, and watches what the tap
/// sets off. On a Simulator a switch, or an element that holds a switch
/// sharing its identifier or that such a switch holds, takes a press held
/// [`SWITCH_HOLD`] on that switch's control ([`switch_control`]), unless the
/// request names its own hold; elsewhere a switch takes a tap, as Android's
/// flip on one (real-app-fixes, design D6). A point off the screen is
/// refused ([`on_the_screen`]). The reply names what the tap landed on
/// ([`landed`]), and the twin a stale ref stood for (`aim::Resolved`).
pub(in crate::handlers) fn click(
    target: &mut Attached,
    call: &Call,
    args: &::wire::Click,
) -> Outcome {
    let session = call.session.as_str();
    let hold = arg("hold", &args.hold)?.map(Duration::from_millis);
    if let Some(text) = args.expect_transient.as_deref()
        && (text.is_empty() || target.mirror.text_visible(text)?)
    {
        return Err(Failure::new(
            code::INVALID_ARGUMENT,
            "--expect-transient needs nonempty text absent before the tap; nothing was tapped",
        ));
    }
    // The selector a tap is aimed by, to find the element again when the
    // replica was rebuilt between finding it and tapping it.
    let mut reselect: Option<(Aim, Duration)> = None;
    let (mut aimed, reference, clicked, found, resolved) = match (
        arg("x", &args.x)?,
        arg("y", &args.y)?,
    ) {
        (Some(x), Some(y)) => {
            let (x, y) = if args.pixels {
                let (width,height,across,down) = target.session(session).last_screenshot.ok_or_else(|| Failure::new(code::INVALID_ARGUMENT, "--pixels requires a screenshot in this session first; use --points for device-point coordinates"))?;
                let current = target.display.size()?;
                if width == 0 || height == 0 || current.width != across || current.height != down {
                    return Err(Failure::new(
                        code::INVALID_ARGUMENT,
                        "screen size changed since the screenshot; take a new screenshot before using --pixels",
                    ));
                }
                (x * across / f64::from(width), y * down / f64::from(height))
            } else {
                (x, y)
            };
            let point = Point::new(x, y);
            on_the_screen(target, point)?;
            (Target::Point(point), None, format!("{x} {y}"), None, None)
        }
        _ => {
            let given = needed(
                "click",
                "target",
                args.target.as_deref().unwrap_or_default(),
            )?;
            let selected;
            let aim = if let Some(label) = given.strip_prefix("alert=") {
                target.catch_up()?;
                if target.mirror.system_dialog().is_none() {
                    return Err(Failure::new(
                        "no_system_alert",
                        "no system alert is visible; take snapshot -i before choosing a button; nothing was tapped",
                    ));
                }
                selected = format!("role=button text=={label}");
                Aim::parse(&selected)?
            } else {
                Aim::parse(given)?
            };
            let wait = timeout(&args.timeout, call)?;
            let (aimed, reference, found, resolved) =
                aim::action_target(target, session, &aim, wait)?;
            if !matches!(aim, Aim::Ref(_)) {
                reselect = Some((aim, wait));
            }
            (aimed, reference, given.to_owned(), found, resolved)
        }
    };
    // The replica first takes in what arrived before the tap, so nothing
    // the tap did not cause is counted as its effect.
    target.mirror.pump()?;
    // How much of the element is in view where the tap goes in; a ref the
    // mirror cannot resolve fails the tap below.
    let element =
        found.or_else(|| reference.and_then(|reference| target.mirror.resolve(reference).ok()));
    // A switch on a Simulator takes a press held on the control it draws
    // (real-app-fixes, design D6).
    let simulator = target.info.class == TargetClass::Simulator;
    let control = match &element {
        Some(element) if simulator => switch_control(target, element)?,
        _ => None,
    };
    let (element, hold) = match control {
        Some(control) => {
            reselect = None;
            aimed = control
                .reference
                .map_or(Target::Point(control.bounds.center()), Target::Ref);
            (Some(control), hold.or(Some(SWITCH_HOLD)))
        }
        None => (element, hold),
    };
    let seen = match &element {
        Some(element) => sight(target, "click", element, &clicked, &mut aimed)?,
        None => None,
    };
    let revision = target.mirror.revision();
    let started = Instant::now();
    let outcome = match target.mirror.act(&Action::Tap {
        target: aimed.clone(),
        hold,
    }) {
        // A selector names what is on the screen now, not an element: a ref
        // the find issued went stale when a toast or a transition rebuilt
        // the replica before the tap, which never went in, so find it again
        // (ambiguity still fails, as the first find does).
        Err(MirrorError::StaleRef { .. }) if reselect.is_some() => {
            let (aim, wait) = reselect.take().unwrap_or_else(|| unreachable!());
            let (again, ..) = aim::action_target(target, session, &aim, wait)?;
            target.mirror.act(&Action::Tap {
                target: again,
                hold,
            })?
        }
        other => other?,
    };
    let dispatch = started.elapsed();
    if !outcome.accepted {
        return Err(rejected("tap"));
    }
    let point = outcome.at.unwrap_or_default();
    // What the tap landed on, taken before the watch takes in what it changed.
    let (hit, missed) = landed(target, session, point, element.as_ref(), &clicked);
    let fresh = target
        .input_notes
        .as_ref()
        .and_then(|notes| notes.activation_wait())
        .is_some();
    let spans = watch(
        target,
        started,
        revision,
        dispatch,
        fresh,
        args.expect_transient.as_deref(),
        arg("waitResponse", &args.wait_response)?
            .map(|ms| Duration::from_millis(ms.clamp(1, RESPONSE_MAX_MS))),
    );
    if args.expect_transient.is_some() && !spans.transient_seen {
        return Err(Failure::new("expectation_failed", "the tap was dispatched, but transient text was not observed within 3000ms; inspect the app before retrying").with_data(json!({"accepted": true})));
    }
    let mut data = Map::new();
    data.insert("clicked".into(), clicked.as_str().into());
    data.insert("ref".into(), reference_json(reference));
    data.insert("hit".into(), hit);
    data.insert("x".into(), point.x.into());
    data.insert("y".into(), point.y.into());
    data.insert("accepted".into(), outcome.accepted.into());
    if args.expect_transient.is_some() {
        data.insert("transientVerified".into(), true.into());
    }
    data.insert("dispatchMs".into(), millis(spans.dispatch).into());
    // Absent, not zero, when the signal never came or the target has none.
    if let Some(frame) = spans.frame_change {
        data.insert("frameChangeMs".into(), millis(frame).into());
    }
    if let Some(tree) = spans.tree_delta {
        data.insert("treeDeltaMs".into(), millis(tree).into());
    }
    data.insert("watchedMs".into(), millis(spans.watched).into());
    if spans.late {
        data.insert("late".into(), true.into());
    }
    let mut warnings: Vec<String> = missed.into_iter().collect();
    if let Some(seen) = seen {
        // A cut edge names the axis; otherwise lists scroll up and down.
        let vertical = !cut_along(&seen, false);
        if !mostly_in_view(&seen, vertical) {
            warnings.push(format!(
                "{clicked} was not mostly in view ({}), so the tap went to the part of it in view, at {point}; scroll --until {clicked} brings it into view first",
                in_view(&seen)
            ));
        }
    }
    // The tap went in, so the click answers what it did whatever ended
    // the watch, a session's cancel among them (design D7 of mcp-server).
    match spans.problem {
        Some(MirrorError::Cancelled) => warnings.push(format!(
            "the tap went in, and a cancel ended the watch of its effects after {} ms; take a snapshot to see what it did",
            spans.watched.as_millis()
        )),
        Some(problem) => warnings.push(format!(
            "the tap went in, but watching its effects failed: {problem}"
        )),
        None => {}
    }
    if let Some(response) = &spans.response {
        match response.settled {
            Some(at) => {
                data.insert("responseMs".into(), millis(at).into());
            }
            None => {
                let bound = response.bound.as_millis();
                warnings.push(if !response.changed {
                    format!("no response within {bound} ms: the screen did not change")
                } else if response.busy {
                    format!("no response within {bound} ms: the app still shows it is working (progress, busy or loading); wait --text or wait --change for it")
                } else {
                    format!("no response within {bound} ms: the screen was still changing")
                });
            }
        }
    }
    // The same click twice in a row with the screen unchanged after both:
    // only a click's watch tells a change, so only clicks are counted.
    let unchanged = spans.frame_change.is_none() && spans.tree_delta.is_none();
    let state = target.session(session);
    let repeated = unchanged && state.stuck.as_deref() == Some(clicked.as_str());
    state.stuck = unchanged.then(|| clicked.clone());
    if repeated {
        warnings.push(format!(
            "no progress: click on {clicked} twice with the screen unchanged; try a different target, or wait --text/--stable before repeating"
        ));
    }
    let warning = (!warnings.is_empty()).then(|| warnings.join("; "));
    Ok(aim::with_resolved(
        Success::new(Value::Object(data)).warn(warning),
        resolved,
    ))
}

/// What a tap at `point` landed on as the replica held it at dispatch, as a
/// click's reply gives it (design D1 of action-verdicts): the element
/// ([`mirror::Mirror::hit`]) by its role, its name and the ref `session`'s
/// snapshots listed it under, null when they did not, as for a plain text
/// that no listing gives a ref (design D2 of android-pass-fixes), or null for
/// no element a listing lists under the point; and, when the click named
/// `aimed`, which `clicked` gives, and the tap landed on an element that is
/// neither it, nor part of it, nor what holds it, the warning that names
/// both, the elements compared, not their refs. The daemon checked what a
/// tap reaches of `aimed` before the tap, so such a tap met a layout that
/// moved under the point after `aimed` was found, or a view over it that
/// cuts nothing of what a tap reaches of it, as a banner system UI draws in
/// a window of its own, inset from the screen's sides; the tap went in all
/// the same, since the replica can lag the app.
pub(super) fn landed(
    target: &mut Attached,
    session: &str,
    point: Point,
    aimed: Option<&Element>,
    clicked: &str,
) -> (Value, Option<String>) {
    let Some(hit) = target.mirror.hit(point) else {
        return (Value::Null, None);
    };
    let held = hit
        .reference
        .filter(|reference| target.session(session).seen.contains(reference));
    let missed = aimed
        .filter(|aimed| {
            !target.mirror.holds(aimed.id, hit.id) && !target.mirror.holds(hit.id, aimed.id)
        })
        .map(|aimed| {
            let named = match held {
                Some(reference) => format!("@{reference} ({})", listed_as(&hit)),
                None => listed_as(&hit),
            };
            format!(
                "the tap at {point} landed on {named}, not on {clicked} ({}): the layout moved under the point or a view lies over it; take a snapshot to see what the tap did",
                listed_as(aimed)
            )
        });
    let json = json!({"role": hit.role.as_str(), "name": hit.name, "ref": reference_json(held)});
    (json, missed)
}

/// An element as the listing names it: by its role and, when it has one,
/// its name, as `button "Sign in"` or `keyboard`.
pub(super) fn listed_as(element: &Element) -> String {
    if element.name.is_empty() {
        element.role.to_string()
    } else {
        format!("{} {:?}", element.role, element.name)
    }
}

/// Refuses `point` when it lies off the screen, in points as a click takes
/// them, with a message that gives the screen's size in points and says a
/// screenshot's pixels are scaled: on the demo pass a model took a 460x1000
/// screenshot's pixels for the 402x874 points of the screen
/// (real-app-fixes, design D5).
pub(super) fn on_the_screen(target: &mut Attached, point: Point) -> Result<(), Failure> {
    let screen = screen(target)?;
    let inside = |value: f64, limit: f64| (0.0..=limit).contains(&value);
    if inside(point.x, screen.width()) && inside(point.y, screen.height()) {
        return Ok(());
    }
    Err(Failure::new(
        code::INVALID_ARGUMENT,
        format!(
            "({}, {}) lies off the screen, {}x{} points: click takes points, not a screenshot's pixels, which are scaled; a screenshot's reply gives its pixels beside the screen's points",
            points(point.x),
            points(point.y),
            points(screen.width()),
            points(screen.height())
        ),
    ))
}
