//! `setup` registers the MCP server with the agent clients on a host: here a
//! throwaway HOME and a PATH of stand-ins, so no real client is touched.

use std::path::Path;
use std::process::Command;

fn stand_in(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct Host {
    root: std::path::PathBuf,
}

impl Host {
    fn new(name: &str) -> Host {
        let root =
            std::env::temp_dir().join(format!("mobipilot-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        stand_in(&root.join("bin"), "mobipilot-mcp", "#!/bin/sh\n");
        stand_in(
            &root.join("bin"),
            "claude",
            &format!("#!/bin/sh\necho \"$@\" >> {}/claude.log\n", root.display()),
        );
        Host { root }
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_mobipilot"))
            .arg("setup")
            .args(args)
            .current_dir(&self.root)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn several_agents_are_registered_at_the_scope_asked_for_and_removed_again() {
    let host = Host::new("all");
    let (code, out, err) = host.run(&[
        "--agent", "cursor", "--agent", "codex", "--scope", "project",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let cursor = std::fs::read_to_string(host.root.join(".cursor/mcp.json")).unwrap();
    assert!(
        cursor.contains("mobipilot-mcp") && cursor.contains("mcpServers"),
        "{cursor}"
    );
    let codex = std::fs::read_to_string(host.root.join(".codex/config.toml")).unwrap();
    assert!(codex.contains("[mcp_servers.mobipilot]"), "{codex}");
    assert!(
        !host.root.join("home/.cursor").exists(),
        "project scope leaves HOME alone"
    );
    let (code, out, err) = host.run(&[
        "--agent", "cursor", "--agent", "codex", "--scope", "project", "--remove",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        !std::fs::read_to_string(host.root.join(".cursor/mcp.json"))
            .unwrap()
            .contains("mobipilot")
    );
    assert!(
        !std::fs::read_to_string(host.root.join(".codex/config.toml"))
            .unwrap()
            .contains("mobipilot")
    );
}

#[test]
fn claude_code_is_registered_through_its_own_mcp_command() {
    let host = Host::new("claude");
    let (code, out, err) = host.run(&["--agent", "claude-code", "--scope", "user"]);
    assert_eq!(code, 0, "{out}{err}");
    let log = std::fs::read_to_string(host.root.join("claude.log")).unwrap();
    assert!(
        log.contains("mcp add --transport stdio --scope user mobipilot -- ")
            && log.contains("mobipilot-mcp"),
        "{log}"
    );
}

#[test]
fn a_dry_run_changes_nothing_and_claude_desktop_has_no_project_scope() {
    let host = Host::new("dry");
    let (code, out, _) = host.run(&["--agent", "cursor", "--scope", "user", "--dry-run"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("would"), "{out}");
    assert!(!host.root.join("home/.cursor").exists());
    let (code, _, err) = host.run(&["--agent", "claude-desktop", "--scope", "project"]);
    assert_eq!(code, 1);
    assert!(err.contains("no project scope"), "{err}");
}

#[test]
fn a_config_that_is_not_json_is_left_as_it_was() {
    let host = Host::new("bad");
    std::fs::create_dir_all(host.root.join("home/.cursor")).unwrap();
    std::fs::write(host.root.join("home/.cursor/mcp.json"), "{not json").unwrap();
    let (code, _, err) = host.run(&["--agent", "cursor", "--scope", "user"]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(
        std::fs::read_to_string(host.root.join("home/.cursor/mcp.json")).unwrap(),
        "{not json"
    );
}
