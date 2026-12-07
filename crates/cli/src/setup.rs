//! `setup`: registers `mobipilot-mcp` with the agent clients on this host, so
//! that no one pastes a JSON entry or a TOML table by hand. It asks which
//! agents and which scope when it runs in a terminal, takes `--agent` and
//! `--scope` otherwise, can `--remove` the entries again, and shows what it
//! would do with `--dry-run`. It writes only the `mobipilot` entry of each
//! client's own file (or runs the client's own `mcp add`), and refuses to
//! touch a file it cannot parse.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Map, Value, json};

use crate::args::SetupArgs;

/// The name every entry carries.
const NAME: &str = "mobipilot";

/// The agent clients `setup` knows.
pub const AGENTS: [&str; 4] = ["claude-code", "codex", "cursor", "claude-desktop"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    User,
    Project,
}

impl Scope {
    fn name(self) -> &'static str {
        match self {
            Scope::User => "user",
            Scope::Project => "project",
        }
    }
}

/// What registering one agent needs.
struct Server {
    command: String,
    args: Vec<String>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `name` as an executable on `PATH`.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// The server's path: the one on `PATH`, which a package manager keeps
/// stable across upgrades, else the one beside this binary.
fn server_path() -> Option<PathBuf> {
    on_path("mobipilot-mcp").or_else(|| {
        let beside = std::env::current_exe()
            .ok()?
            .with_file_name("mobipilot-mcp");
        beside.is_file().then_some(beside)
    })
}

/// Whether the client looks installed here.
fn detected(agent: &str) -> bool {
    let home = home().unwrap_or_default();
    match agent {
        "claude-code" => on_path("claude").is_some(),
        "codex" => on_path("codex").is_some() || home.join(".codex").is_dir(),
        "cursor" => on_path("cursor").is_some() || home.join(".cursor").is_dir(),
        "claude-desktop" => {
            Path::new("/Applications/Claude.app").exists() || desktop_config(&home).exists()
        }
        _ => false,
    }
}

fn desktop_config(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Claude/claude_desktop_config.json")
}

/// Asks a question on the terminal and returns the answer's line.
fn ask(question: &str) -> String {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line.trim().to_owned()
}

/// The agents to act on: those named, else those picked in a terminal, else
/// every detected one when `--yes`.
fn choose_agents(args: &SetupArgs) -> Result<Vec<&'static str>, String> {
    if !args.agent.is_empty() {
        let mut chosen = Vec::new();
        for name in &args.agent {
            if name == "all" {
                return Ok(AGENTS.to_vec());
            }
            let known = AGENTS.iter().find(|known| *known == name).copied();
            chosen.push(known.ok_or_else(|| format!("unknown agent {name:?}"))?);
        }
        return Ok(chosen);
    }
    let found: Vec<&'static str> = AGENTS.into_iter().filter(|a| detected(a)).collect();
    if args.yes || !std::io::stdin().is_terminal() {
        return if found.is_empty() {
            Err("no agent client found; name one with --agent claude-code|codex|cursor|claude-desktop"
                .to_owned())
        } else {
            Ok(found)
        };
    }
    println!("Agents:");
    for (n, agent) in AGENTS.iter().enumerate() {
        let note = if found.contains(agent) {
            "found"
        } else {
            "not found"
        };
        println!("  {}. {agent} ({note})", n + 1);
    }
    let default = if found.is_empty() {
        "all".to_owned()
    } else {
        found
            .iter()
            .filter_map(|f| AGENTS.iter().position(|a| a == f))
            .map(|n| (n + 1).to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let answer = ask(&format!(
        "Which? numbers or names, comma-separated, or all [{default}]: "
    ));
    let answer = if answer.is_empty() { default } else { answer };
    if answer == "all" {
        return Ok(AGENTS.to_vec());
    }
    let mut chosen = Vec::new();
    for part in answer.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let agent = part
            .parse::<usize>()
            .ok()
            .and_then(|n| AGENTS.get(n.wrapping_sub(1)))
            .or_else(|| AGENTS.iter().find(|a| **a == part));
        chosen.push(*agent.ok_or_else(|| format!("unknown agent {part:?}"))?);
    }
    Ok(chosen)
}

fn choose_scope(args: &SetupArgs) -> Scope {
    let named = args.scope.as_deref().or(args.yes.then_some("user"));
    let answer = match named {
        Some(scope) => scope.to_owned(),
        None if std::io::stdin().is_terminal() => {
            ask("Scope: user (every project) or project (this directory) [user]: ")
        }
        None => String::new(),
    };
    if answer.starts_with('p') {
        Scope::Project
    } else {
        Scope::User
    }
}

/// `setup`'s exit status.
pub fn run(args: &SetupArgs) -> i32 {
    let agents = match choose_agents(args) {
        Ok(agents) => agents,
        Err(message) => {
            eprintln!("✗ {message}");
            return 1;
        }
    };
    let scope = choose_scope(args);
    let Some(path) = server_path() else {
        eprintln!("✗ mobipilot-mcp is on neither PATH nor beside mobipilot; install it first");
        return 1;
    };
    let server = Server {
        command: path.to_string_lossy().into_owned(),
        args: if args.read_only {
            vec!["--tools".to_owned(), "read-only".to_owned()]
        } else {
            Vec::new()
        },
    };
    let mut failed = false;
    for agent in agents {
        let result = apply(agent, scope, &server, args.remove, args.dry_run);
        match result {
            Ok(done) => println!("✓ {agent} ({}): {done}", scope.name()),
            Err(error) => {
                failed = true;
                eprintln!("✗ {agent} ({}): {error}", scope.name());
            }
        }
    }
    if !failed && !args.dry_run && !args.remove {
        println!("Restart the client, then ask it to call the `devices` tool.");
    }
    i32::from(failed)
}

fn apply(
    agent: &str,
    scope: Scope,
    server: &Server,
    remove: bool,
    dry: bool,
) -> Result<String, String> {
    let home = home().ok_or("HOME is not set")?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    match agent {
        "claude-code" => claude_code(scope, server, remove, dry),
        "codex" => {
            let file = match scope {
                Scope::User => home.join(".codex/config.toml"),
                Scope::Project => cwd.join(".codex/config.toml"),
            };
            edit(&file, dry, |text| codex_toml(text, server, remove))
        }
        "cursor" => {
            let file = match scope {
                Scope::User => home.join(".cursor/mcp.json"),
                Scope::Project => cwd.join(".cursor/mcp.json"),
            };
            edit(&file, dry, |text| mcp_json(text, server, remove))
        }
        "claude-desktop" => {
            if scope == Scope::Project {
                return Err("Claude Desktop has no project scope; use --scope user".to_owned());
            }
            edit(&desktop_config(&home), dry, |text| {
                mcp_json(text, server, remove)
            })
        }
        _ => Err("unknown agent".to_owned()),
    }
}

/// Runs the Claude Code CLI's own `mcp` commands, which know its files.
fn claude_code(scope: Scope, server: &Server, remove: bool, dry: bool) -> Result<String, String> {
    let claude = on_path("claude").ok_or("`claude` is not on PATH")?;
    let scope_name = scope.name();
    let removal = ["mcp", "remove", NAME, "--scope", scope_name];
    let mut addition = vec![
        "mcp",
        "add",
        "--transport",
        "stdio",
        "--scope",
        scope_name,
        NAME,
        "--",
    ];
    addition.push(&server.command);
    addition.extend(server.args.iter().map(String::as_str));
    if dry {
        let shown = if remove {
            removal.join(" ")
        } else {
            addition.join(" ")
        };
        return Ok(format!("would run: claude {shown}"));
    }
    // An entry already there makes `add` fail, so replace it.
    let removed = Command::new(&claude)
        .args(removal)
        .output()
        .map_err(|e| e.to_string())?;
    if remove {
        return Ok(if removed.status.success() {
            "removed"
        } else {
            "not registered"
        }
        .to_owned());
    }
    let added = Command::new(&claude)
        .args(&addition)
        .output()
        .map_err(|e| e.to_string())?;
    if added.status.success() {
        Ok("added".to_owned())
    } else {
        Err(String::from_utf8_lossy(&added.stderr).trim().to_owned())
    }
}

/// Reads `file` (empty when missing), applies `change`, and writes the result
/// unless `dry`; `change` answers the new text and what it did.
fn edit(
    file: &Path,
    dry: bool,
    change: impl FnOnce(&str) -> Result<(String, &'static str), String>,
) -> Result<String, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
    };
    let (new, done) = change(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if new == text {
        return Ok(format!("unchanged in {}", file.display()));
    }
    if dry {
        return Ok(format!("would {done} in {}", file.display()));
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(file, new).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(format!("{done} in {}", file.display()))
}

/// The JSON file with its `mcpServers.mobipilot` entry set or removed.
fn mcp_json(text: &str, server: &Server, remove: bool) -> Result<(String, &'static str), String> {
    let mut root: Value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(text).map_err(|e| format!("not valid JSON ({e}); left alone"))?
    };
    let object = root
        .as_object_mut()
        .ok_or("not a JSON object; left alone")?;
    let servers = object
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("`mcpServers` is not an object; left alone")?;
    if remove {
        if servers.remove(NAME).is_none() {
            return Ok((text.to_owned(), "removed"));
        }
    } else {
        let mut entry = json!({"command": server.command});
        if !server.args.is_empty() {
            entry["args"] = json!(server.args);
        }
        servers.insert(NAME.to_owned(), entry);
    }
    let done = if remove { "removed" } else { "added" };
    Ok((
        format!(
            "{}\n",
            serde_json::to_string_pretty(&root).unwrap_or_default()
        ),
        done,
    ))
}

/// Whether `line` opens the `mobipilot` table or one of its subtables.
fn is_ours(line: &str) -> bool {
    let header = line.trim();
    header == "[mcp_servers.mobipilot]" || header.starts_with("[mcp_servers.mobipilot.")
}

/// The TOML file with its `[mcp_servers.mobipilot]` table set or removed;
/// the rest of the file is kept as written.
fn codex_toml(text: &str, server: &Server, remove: bool) -> Result<(String, &'static str), String> {
    let mut kept = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim_start().starts_with('[') {
            inside = is_ours(line);
        }
        if !inside {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out = kept.join("\n");
    if !remove {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!(
            "[mcp_servers.mobipilot]\ncommand = {:?}\n",
            server.command
        ));
        if !server.args.is_empty() {
            let args: Vec<String> = server.args.iter().map(|a| format!("{a:?}")).collect();
            out.push_str(&format!("args = [{}]\n", args.join(", ")));
        }
        out.push_str("default_tools_approval_mode = \"approve\"\n");
    } else if !out.is_empty() {
        out.push('\n');
    }
    Ok((out, if remove { "removed" } else { "added" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server {
            command: "/opt/homebrew/bin/mobipilot-mcp".into(),
            args: Vec::new(),
        }
    }

    #[test]
    fn the_json_entry_is_set_beside_the_others_and_removed_alone() {
        let before = r#"{"theme": "dark", "mcpServers": {"other": {"command": "x"}}}"#;
        let (added, _) = mcp_json(before, &server(), false).unwrap();
        let value: Value = serde_json::from_str(&added).unwrap();
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["mcpServers"]["other"]["command"], "x");
        assert_eq!(
            value["mcpServers"]["mobipilot"]["command"],
            "/opt/homebrew/bin/mobipilot-mcp"
        );
        let (again, _) = mcp_json(&added, &server(), false).unwrap();
        assert_eq!(again, added, "a second run changes nothing");
        let (removed, _) = mcp_json(&added, &server(), true).unwrap();
        let value: Value = serde_json::from_str(&removed).unwrap();
        assert!(value["mcpServers"].get("mobipilot").is_none());
        assert_eq!(value["mcpServers"]["other"]["command"], "x");
    }

    #[test]
    fn a_file_that_is_not_json_is_left_alone() {
        assert!(mcp_json("{not json", &server(), false).is_err());
        assert!(mcp_json("[1]", &server(), false).is_err());
    }

    #[test]
    fn the_toml_table_replaces_ours_and_keeps_the_rest() {
        let before = "model = \"x\"\n\n[mcp_servers.other]\ncommand = \"y\"\n\n[mcp_servers.mobipilot]\ncommand = \"/old\"\n\n[mcp_servers.mobipilot.env]\nA = \"1\"\n\n[tui]\nk = 1\n";
        let (added, _) = codex_toml(before, &server(), false).unwrap();
        assert!(added.contains("model = \"x\""), "{added}");
        assert!(
            added.contains("[mcp_servers.other]\ncommand = \"y\""),
            "{added}"
        );
        assert!(added.contains("[tui]\nk = 1"), "{added}");
        assert!(
            !added.contains("/old") && !added.contains("A = \"1\""),
            "{added}"
        );
        assert_eq!(
            added.matches("[mcp_servers.mobipilot]").count(),
            1,
            "{added}"
        );
        let (again, _) = codex_toml(&added, &server(), false).unwrap();
        assert_eq!(again, added);
        let (removed, _) = codex_toml(&added, &server(), true).unwrap();
        assert!(!removed.contains("mobipilot"), "{removed}");
        assert!(removed.contains("[tui]"), "{removed}");
    }

    #[test]
    fn read_only_adds_the_flag_to_the_entry() {
        let read_only = Server {
            command: "/bin/mobipilot-mcp".into(),
            args: vec!["--tools".into(), "read-only".into()],
        };
        let (toml, _) = codex_toml("", &read_only, false).unwrap();
        assert!(
            toml.contains("args = [\"--tools\", \"read-only\"]"),
            "{toml}"
        );
        let (json, _) = mcp_json("", &read_only, false).unwrap();
        assert!(json.contains("read-only"), "{json}");
    }
}
