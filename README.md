# Mobipilot

Drive Android devices and emulators, iOS Simulators and physical iPhones from an AI agent, with low latency per tap-and-observe step.

A daemon keeps a live mirror of each attached screen (windows, accessibility tree, latest frame) and answers snapshots, waits and settle checks from it, instead of re-reading the device and sleeping on every call. Two front ends share it:

- `mobipilot`: a CLI that follows [agent-browser](https://github.com/vercel-labs/agent-browser)'s grammar, `@eN` refs and JSON envelope.
- `mobipilot-mcp`: an MCP server exposing the same tools to Claude Code, Claude Desktop, Codex or Cursor.

> **Experimental.** The drivers use private Apple and hidden Android interfaces. This is development tooling; never ship it inside an app.

## Fork notice

Mobipilot is a renamed fork of [gesposito/mobile-agent](https://github.com/gesposito/mobile-agent). All of the design and the code are the original author's work; thank you for building it and releasing it under the MIT License. This fork renames it, to avoid a clash with the original, adds a CI build that publishes ready-made binaries, so that a machine installs them instead of compiling Rust, and the changes below. The fork follows its own course and takes nothing further from the original; its release flow is `.github/workflows/release.yml`.

### Changes from the original

Each is in the git history under its own commit; the measurements are in `docs/reference.md` and `CHANGELOG.md`.

- **Fewer agent turns.** The MCP server has a `batch` tool (steps run in order in one call, stopping at the first failure, ending with the screen's delta) and `expect`, `expectGone` and `snapshot` on its action tools, so a plannable sequence is one call. On an Android phone, a scripted five-step task took 10 calls one by one (act, then snapshot) and 1 as a batch; no agent run has been timed. An action's delta is read at its first effect, without a settle, so a screen that never rests no longer costs 3 s per action; `--expect` waits for its text without settling first.
- **Frame streams.** Android devices get a change signal from scrcpy's server, and an iPhone from the macOS camera stack when the Camera permission is given, so a click reports `first frame change` 30 to 150 ms before its first tree delta. `docs/reference.md` says, with the numbers, when to leave frames on or turn them off.
- **Android fixes.** The screen's size is read from the default display, not scrcpy's capture display (wrong screenshot scale and scroll strokes before), and scrcpy's frames never extend a settle's quiet window.
- **Acting more reliably.** Refs are re-verified before a click or fill; `ambiguous_match` names the click that picks each candidate; a stale ref says what removed it; `type --verify-each` retries a dropped key; `fill` focuses the requested field with the keyboard open; `fill` reads the field at once after the keys.
- **More ways to select and tap.** `nth=` and `text=Name#2` pick the nth match; `role=` combines with text; `tap --pixels` and `tap --points` tell screenshot pixels from device points; deep-link URLs have their spaces encoded.
- **Waits and settling.** `wait --stable` waits on the tree alone; `wait` takes several `--text` values at once; `wait` for an element or text lists the screen it found, with `--gone`; a settle ignores the caret, holds for new spinners and reports its re-reads; `click --expect-transient` sees a toast before it is gone.
- **Snapshots and keyboards.** Snapshots warn of a modal covering the page and of a visible keyboard, and `snapshot --hints` names unnamed controls; `keyboard status` and `keyboard hide`; `alert accept|dismiss` needs an exact button label; `permission grant|reset` is scoped to one app.
- **Sessions and tracing.** A device gets a session of its own by default, so refs, claims and cancel do not cross; a batch keeps an explicit session; `--trace` appends redacted JSONL request timings; errors carry a `Next:` step.
- **Batch files and timing.** `batch --file` reads argv arrays or command strings; `--ms` and `sleep` work inside a batch; `type --delay` paces keys; `--record FILE` writes the actions that succeeded as a batch file with stable selectors and `${VAR}` placeholders for any text not shown to be plain (`--record-as`), and `batch --file` replays it (Reference).
- **iPhone and Simulator.** `get page` reads Safari's page text on a Simulator through the Web Inspector; the camera path for iPhone frames allows screen-capture devices before the first AVFoundation use (it listed no phone without that).
- **Install and agent docs.** A Homebrew tap (`brew install mobipilot`) updated by each release, and `AGENTS.md` for agents: new-machine install, parallel runs, when to batch, and when to turn frames on or off.

## Install (prebuilt, no Rust needed)

With Homebrew, on a Mac with Apple silicon:

```sh
brew tap BuiHung1612/tap
brew install mobipilot        # mobipilot, mobipilot-daemon, mobipilot-mcp on PATH; brew upgrade mobipilot later
mobipilot devices
```

Or from the release, with [`gh`](https://cli.github.com) signed in (binaries are attached to each [release](https://github.com/BuiHung1612/mobile-agent/releases)):

```sh
scripts/install.sh            # newest release into ~/.local/bin (BIN_DIR to change)
scripts/install.sh <tag>      # a specific release, a tag from the releases page
```

The script checks the SHA-256 sum and installs the same three binaries; the CLI starts the daemon it finds beside itself. Make sure `~/.local/bin` is on `PATH`.

### Add it to your agent

One command registers the MCP server with the clients you pick:

```sh
mobipilot setup                                   # asks which agents and which scope
mobipilot setup --agent claude-code --agent codex --scope user
mobipilot setup --agent all --yes                 # every client found, user scope, no questions
mobipilot setup --agent cursor --scope project --dry-run   # show the change, make none
mobipilot setup --agent codex --remove            # take the entry out again
```

Agents: `claude-code`, `codex`, `cursor`, `claude-desktop`. Scope `user` registers it for every project, `project` for the current directory (Claude Desktop has user scope only). `--read-only` registers the server with `--tools read-only`, for a client that may only look. It writes only the `mobipilot` entry of each client's own file (Claude Code through its own `claude mcp add`), keeps the rest, and leaves a file it cannot parse as it was. Restart the client, then ask it to call the `devices` tool.

By hand, the entry is the path `which mobipilot-mcp` prints as the command: `claude mcp add --transport stdio mobipilot -- "$(which mobipilot-mcp)"` for Claude Code, `[mcp_servers.mobipilot]` with `command = "..."` in `~/.codex/config.toml` for Codex, and `{"mcpServers": {"mobipilot": {"command": "..."}}}` in `~/.cursor/mcp.json` or Claude Desktop's `claude_desktop_config.json` (full path, since those apps do not read your `PATH`). A non-interactive `claude -p` needs `--allowedTools 'mcp__mobipilot__*'`. Without MCP, `mobipilot help agent` prints the CLI's guide, and [AGENTS.md](AGENTS.md) says how to work safely and with few turns. More on each client: [docs/reference.md](docs/reference.md#agent-surfaces).

### Requirements at run time

| Target | Needs |
|---|---|
| iOS Simulator, iPhone | macOS on Apple silicon, Xcode 26 or 27 (`xcode-select`) with a Simulator runtime |
| Android | `adb` from the Android SDK's platform-tools; an AVD for an emulator |

Linux is Android-only and has no prebuilt binary in this fork; build it from source.

### Physical iPhone: sign and install the runner

Only a **physical iPhone** needs this. The iOS Simulator and Android need nothing installed by you: the Simulator is read from the Mac, and Android's small agent is pushed for you.

An iPhone can only be read by an XCTest runner app running on the phone, and iOS only installs an app signed for that phone. A runner signed by someone else cannot be shared, so **the release does not contain it**: you build and sign it once, with your own Apple development certificate. It takes a clone of this repository, Xcode with the iPhoneOS SDK, and an Apple ID signed in at Xcode > Settings > Accounts.

1. On the phone: Developer Mode on (Settings > Privacy & Security), the Mac trusted over the cable, the phone unlocked.
2. From a clone: `agent-ios/build.sh --list` shows which team, certificate and profile it would use and builds nothing; `agent-ios/build.sh` builds and signs the runner into `agent-ios/dist/`. With several teams in your keychain it asks you to choose with `MOBIPILOT_IOS_TEAM=<team id>` instead of guessing.
3. Installed with Homebrew (no clone beside the binary)? Point the daemon at the bundle you just built: `export MOBIPILOT_IOS_RUNNER_APP=<clone>/agent-ios/dist/MobipilotRunner-Runner.app`.
4. `mobipilot doctor` (read-only) reports `ios-signing`, `ios-runner` and `ios-devices`. The first `mobipilot --device <udid> snapshot -i` then **installs the runner on the phone** (`dev.mobipilot.runner`) and starts it.

A free personal Apple ID has no profile for the runner until Xcode makes one, and Apple limits free profiles to 7 days (Apple's rule, not measured here); a paid team's profile lasts about a year. Wi-Fi works after a one-time cable setup, and a phone that sleeps leaves the list until it is unlocked. All of it, with the error codes and fixes, is in `docs/ios-setup.md`.

## Cutting a release

Releases are dispatched, never triggered by a tag, so a commit is built once: CI builds and tests every push to main, and the release workflow (`.github/workflows/release.yml`) refuses a commit CI has not passed on, builds the tarball, builds the tarball, attests it, verifies it on another runner, and only then creates the tag on that commit and uploads the tarball and its checksum. Try it first with `dry_run`, which publishes nothing and keeps the tarball as a workflow artifact (`dry_run` defaults to true; a release needs `-f dry_run=false`):

```sh
gh workflow run release.yml -f tag=<tag> -f dry_run=true     # build, attest and verify; publishes nothing
gh workflow run release.yml -f tag=<tag> -f dry_run=false    # the same, then publish
```

Check a downloaded release with `gh attestation verify mobipilot-aarch64-apple-darwin.tar.gz -R BuiHung1612/mobile-agent --signer-workflow BuiHung1612/mobile-agent/.github/workflows/release.yml` (see [docs/reference.md](docs/reference.md#install)). `scripts/release.sh` is only the local fallback and its releases carry no attestation.

## Build from source

Only for `main` between releases, a change of your own, or Linux. Needs rustup (the toolchain is pinned in `rust-toolchain.toml`), and on macOS Xcode and `brew install jpeg-turbo`.

```sh
SKIP_AGENT_BUILD=1 cargo build --release   # target/release/mobipilot{,-daemon,-mcp}
```

`SKIP_AGENT_BUILD=1` skips the Android agent, which needs a JDK, `kotlinc` and an Android SDK; leave it out to embed the agent. The full requirements are in [docs/reference.md](docs/reference.md#build).

## More

- [docs/reference.md](docs/reference.md): the full upstream README (usage, agent guide, measurements, limitations).
- [docs/overview.md](docs/overview.md): how the design compares with Maestro, agent-device and Appium.
- [CONTRIBUTING.md](CONTRIBUTING.md), [CHANGELOG.md](CHANGELOG.md), [SECURITY.md](SECURITY.md).

## License

MIT, as upstream: [LICENSE](LICENSE), [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
