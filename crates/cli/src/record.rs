//! `--record FILE`: each action that went in and met its expectations is
//! appended as one step of a batch file, which `batch --file FILE` replays.
//! The file is `{"mobipilot_recording": 1, "secrets": [...], "steps":
//! [[argv], ...], "warnings": [{"step", "message"}]}`.
//!
//! A step names its element by a stable selector (`#id`, else `role=R
//! text==NAME`) read from the screen before the action when the command
//! gave a ref, which does not survive a session; a ref that names nothing
//! stable is recorded as given, with a warning. Typed text is written as
//! text only when the field was identified, is not secret-looking and the
//! daemon read it back unmasked; otherwise, and for `--record-as VAR`, it
//! is written as `${VAR}`; replay reads each name `secrets` lists from the environment.
//! `open --env` and `link` with a query, fragment or credentials are not
//! recorded, their values may be secrets; the reply's warning says so.
//! Reads (snapshot, get, screenshot, wait) are not recorded.

use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
};

use serde_json::{Value, json};

use crate::{Settings, args::Command, client::Reply};

/// What the screen showed of a ref's element before the action.
pub(crate) struct Probe {
    selector: Option<String>,
    secret: bool,
}

/// One step on its way to the file.
struct Step {
    argv: Vec<String>,
    /// Where in `argv` typed text stands, when the command types text.
    text_at: Option<usize>,
    /// The placeholder the user asked for, or the field's masking makes.
    var: Option<String>,
    masked: bool,
    warnings: Vec<String>,
    /// Why the step is not recorded at all.
    skip: Option<String>,
}

fn is_ref(target: &str) -> bool {
    let id = target
        .strip_prefix('@')
        .or_else(|| target.strip_prefix("ref="))
        .unwrap_or(target);
    id.strip_prefix('e')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The element a text command or a click names, when it is a single target.
fn target_of(command: &Command) -> Option<&str> {
    match command {
        Command::Click(a) if a.points.is_none() && a.pixels.is_none() && a.target.len() == 1 => {
            a.target.first().map(String::as_str)
        }
        Command::Fill(a) => Some(&a.target),
        Command::Type(a) if a.args.len() == 2 => a.args.first().map(String::as_str),
        _ => None,
    }
}

/// Whether a field's id or name says it holds a secret. ponytail: a name
/// heuristic, since the tree carries no secure flag; `--record-as` covers
/// the rest.
fn looks_secret(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    ["pass", "pin", "otp", "secret", "token", "cvv", "code"]
        .iter()
        .any(|w| word.contains(w))
}

/// The role, name and id of the first line of a scoped listing:
/// `- textbox "Email" [id=login-email, ref=e2, ...]`.
fn parse_line(listing: &str) -> Option<(String, String, Option<String>)> {
    let line = listing.lines().next()?.trim_start().strip_prefix("- ")?;
    let (role, rest) = line
        .split_once(' ')
        .map_or((line, ""), |(r, rest)| (r, rest));
    let mut name = String::new();
    let mut rest = rest;
    if let Some(quoted) = rest.strip_prefix('"') {
        let mut end = None;
        let mut escaped = false;
        for (i, c) in quoted.char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let end = end?;
        name = serde_json::from_str::<String>(&format!("\"{}\"", &quoted[..end]))
            .unwrap_or_else(|_| quoted[..end].to_owned());
        rest = &quoted[end + 1..];
    }
    let id = rest.split_once("id=").map(|(_, tail)| {
        tail.split([',', ']'])
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned()
    });
    Some((role.to_owned(), name, id.filter(|id| !id.is_empty())))
}

/// Reads the element a ref names before the action changes the screen;
/// `None` without `--record`, for a selector, or for a ref that is gone.
pub(crate) fn probe(command: &Command, settings: &Settings) -> Option<Probe> {
    settings.record.as_ref()?;
    let target = target_of(command)
        .filter(|t| is_ref(t) || matches!(command, Command::Fill(_) | Command::Type(_)))?;
    let listing = crate::ask(
        settings,
        wire::Command::Snapshot(wire::Snapshot {
            interactive: true,
            scope: Some(target.to_owned()),
            peek: true,
            ..wire::Snapshot::default()
        }),
    )
    .filter(|r| r.success)?;
    let (role, name, id) = parse_line(listing.data["snapshot"].as_str()?)?;
    let secret = looks_secret(&name) || id.as_deref().is_some_and(looks_secret);
    let selector = match (id, name.is_empty()) {
        (Some(id), _) => Some(format!("#{id}")),
        (None, false) => Some(format!("role={role} text=={name}")),
        (None, true) => None,
    };
    Some(Probe { selector, secret })
}

/// The first named element the action's delta added: its heading, else
/// the first of any role.
fn expect_of(reply: &Reply) -> Option<String> {
    let after = &reply.data["after"]["snapshot"];
    let mut named = Vec::new();
    match after["kind"].as_str() {
        Some("delta") => {
            for change in after["changes"].as_array()? {
                if change["op"] == "add" {
                    named.push((
                        change["node"]["role"].as_str()?,
                        change["node"]["name"].as_str()?,
                    ));
                }
            }
        }
        Some("full") => {
            for node in after["refs"].as_object()?.values() {
                named.push((node["role"].as_str()?, node["name"].as_str()?));
            }
        }
        _ => return None,
    }
    named.retain(|(_, name)| !name.is_empty());
    let pick = named
        .iter()
        .find(|(role, _)| *role == "heading")
        .or(named.first())?;
    Some(pick.1.to_owned())
}

fn step_of(command: &Command, probe: Option<Probe>, reply: &Reply) -> Option<Step> {
    let mut step = Step {
        argv: Vec::new(),
        text_at: None,
        var: None,
        masked: false,
        warnings: Vec::new(),
        skip: None,
    };
    let selector = |given: &str, action: &str, step: &mut Step| -> String {
        let derived = probe
            .as_ref()
            .filter(|_| is_ref(given))
            .and_then(|p| p.selector.clone());
        if is_ref(given) && derived.is_none() {
            step.warnings.push(format!(
                "{action} {given}: no stable selector (no id, no name); recorded with the ref, which will not survive a session"
            ));
        }
        derived.unwrap_or_else(|| given.to_owned())
    };
    // Typed text is plain only when the field was identified, its name
    // does not look secret and the daemon read the text back unmasked;
    // anything else is a secret placeholder.
    let not_plain = |given: Option<&str>| {
        probe.as_ref().is_none_or(|p| p.secret)
            || given.is_some_and(looks_secret)
            || reply.data["verified"] != "text"
    };
    let mut derive_expect = false;
    let mut flags = None;
    match command {
        Command::Click(a) => {
            step.argv.push("click".into());
            if let Some(points) = &a.points {
                step.argv.extend(["--points".into(), points.clone()]);
            } else if let Some(pixels) = &a.pixels {
                step.argv.extend(["--pixels".into(), pixels.clone()]);
            } else if a.target.len() == 1 {
                let sel = selector(&a.target[0], "click", &mut step);
                step.argv.push(sel);
            } else {
                step.argv.extend(a.target.iter().cloned());
            }
            if a.points.is_some() || a.pixels.is_some() || a.target.len() == 2 {
                step.warnings.push("click by coordinates: recorded as given, it only fits the same screen size and layout".into());
            }
            if let Some(ms) = a.hold {
                step.argv.extend(["--hold".into(), ms.to_string()]);
            }
            derive_expect = true;
            flags = Some(&a.after);
        }
        Command::Fill(a) => {
            step.masked = not_plain(Some(&a.target));
            step.var = a.record_as.clone();
            let sel = selector(&a.target, "fill", &mut step);
            step.argv.extend(["fill".into(), sel, a.text.clone()]);
            step.text_at = Some(2);
            flags = Some(&a.after);
        }
        Command::Type(a) => {
            step.var = a.record_as.clone();
            step.argv.push("type".into());
            step.masked = not_plain(
                a.args
                    .first()
                    .filter(|_| a.args.len() == 2)
                    .map(String::as_str),
            );
            if let [given, _] = a.args.as_slice() {
                let sel = selector(given, "type", &mut step);
                step.argv.push(sel);
            }
            if let Some(ms) = a.delay {
                step.argv.extend(["--delay".into(), ms.to_string()]);
            }
            if a.verify_each {
                step.argv.push("--verify-each".into());
            }
            step.argv.push(a.args.last()?.clone());
            step.text_at = Some(step.argv.len() - 1);
            flags = Some(&a.after);
        }
        Command::Press(a) => {
            step.argv.extend(["press".into(), a.key.clone()]);
            derive_expect = true;
            flags = Some(&a.after);
        }
        Command::Swipe(a) => {
            step.argv.push("swipe".into());
            step.argv.extend(a.args.iter().cloned());
            if let Some(ms) = a.duration {
                step.argv.extend(["--duration".into(), ms.to_string()]);
            }
            derive_expect = true;
            flags = Some(&a.after);
        }
        Command::Scroll(a) => {
            step.argv.push("scroll".into());
            step.argv.extend(a.direction.clone());
            step.argv.extend(a.amount.map(|n| n.to_string()));
            for (flag, value) in [("--selector", &a.selector), ("--until", &a.until)] {
                if let Some(value) = value {
                    step.argv.extend([flag.into(), value.clone()]);
                }
            }
            derive_expect = true;
            flags = Some(&a.after);
        }
        Command::Open(a) => {
            step.argv.extend(["open".into(), a.app.clone()]);
            if a.relaunch {
                step.argv.push("--relaunch".into());
            }
            if !a.env.is_empty() {
                step.skip = Some("open --env is not recorded, its values may be secrets; add the step to the file by hand".into());
            }
        }
        Command::Link(a) => {
            step.argv.extend(["link".into(), a.url.clone()]);
            if a.url.contains(['?', '#', '@']) {
                step.skip = Some("link with a query, fragment or credentials is not recorded, they may hold tokens; add the step to the file by hand".into());
            }
            if let Some(app) = &a.app {
                step.argv.extend(["--app".into(), app.clone()]);
            }
            if a.no_confirm {
                step.argv.push("--no-confirm".into());
            }
        }
        Command::Close(a) => {
            step.argv.push("close".into());
            if a.keep {
                step.argv.push("--keep".into());
            }
        }
        _ => return None,
    }
    if let Some(after) = flags {
        let expect = match (&after.expect, &after.expect_gone) {
            (Some(text), _) => Some(format!("--expect={text}")),
            (None, Some(text)) => Some(format!("--expect-gone={text}")),
            _ => derive_expect
                .then(|| expect_of(reply))
                .flatten()
                .map(|text| format!("--expect={text}")),
        };
        step.argv.extend(expect);
    }
    Some(step)
}

/// Records `command`, which succeeded, as a step; a failure to write leaves
/// a warning on the reply, the action having run.
pub(crate) fn step(
    command: &Command,
    probe: Option<Probe>,
    reply: &mut Reply,
    settings: &Settings,
    cwd: &Path,
) {
    let Some(path) = &settings.record else { return };
    if !reply.success {
        return;
    }
    let Some(step) = step_of(command, probe, reply) else {
        return;
    };
    let mut notes = step.warnings.clone();
    if let Some(why) = &step.skip {
        notes.push(why.clone());
    } else if let Err(error) = append(&cwd.join(path), step) {
        notes.push(format!(
            "record append failed: {error}; the command already ran, do not retry it merely to recover the recording"
        ));
    }
    if !notes.is_empty() {
        let note = notes.join("; ");
        reply.warning = Some(
            reply
                .warning
                .take()
                .map_or_else(|| note.clone(), |w| format!("{w}; {note}")),
        );
    }
}

/// Adds `step` to the recording at `path`: the file is read, extended and
/// replaced whole by a rename, so a reader never sees half a step.
fn append(path: &Path, mut step: Step) -> io::Result<()> {
    let mut file = match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .ok()
            .filter(|v| v["steps"].is_array() && v["mobipilot_recording"] == 1)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the file is not a mobipilot recording; not overwritten",
                )
            })?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            json!({"mobipilot_recording": 1, "secrets": [], "steps": [], "warnings": []})
        }
        Err(error) => return Err(error),
    };
    let number = file["steps"].as_array().map_or(0, Vec::len) + 1;
    if let Some(at) = step.text_at {
        let var = step
            .var
            .take()
            .or_else(|| step.masked.then(|| format!("SECRET_{number}")));
        if let Some(var) = var {
            step.argv[at] = format!("${{{var}}}");
            let secrets = file["secrets"]
                .as_array_mut()
                .ok_or_else(|| io::Error::other("bad recording"))?;
            if !secrets.iter().any(|s| *s == var) {
                secrets.push(var.clone().into());
            }
            if step.masked {
                step.warnings.push(format!("the field is masked, secret-looking or not identified, so its text is recorded as ${{{var}}}; set {var} to replay (--record-as names it)"));
            }
        }
    }
    file["steps"]
        .as_array_mut()
        .ok_or_else(|| io::Error::other("bad recording"))?
        .push(json!(step.argv));
    if let Some(list) = file["warnings"].as_array_mut() {
        list.extend(
            step.warnings
                .iter()
                .map(|m| json!({"step": number, "message": m})),
        );
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&tmp)?
        .write_all(format!("{file:#}\n").as_bytes())?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scoped_line_gives_role_name_and_id() {
        assert_eq!(
            parse_line("- textbox \"Say \\\"hi\\\"\" [id=login-user, ref=e2]\n  - x"),
            Some((
                "textbox".into(),
                "Say \"hi\"".into(),
                Some("login-user".into())
            ))
        );
        assert_eq!(
            parse_line("- button [ref=e3]"),
            Some(("button".into(), String::new(), None))
        );
        assert!(
            is_ref("@e3")
                && is_ref("ref=e3")
                && is_ref("e3")
                && !is_ref("#e3")
                && !is_ref("text=e3")
        );
    }
}
