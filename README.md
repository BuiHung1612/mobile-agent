# Mobipilot

Drive Android devices and emulators, iOS Simulators and physical iPhones from an AI agent, with low latency per tap-and-observe step.

A daemon keeps a live mirror of each attached screen (windows, accessibility tree, latest frame) and answers snapshots, waits and settle checks from it, instead of re-reading the device and sleeping on every call. Two front ends share it:

- `mobipilot`: a CLI that follows [agent-browser](https://github.com/vercel-labs/agent-browser)'s grammar, `@eN` refs and JSON envelope.
- `mobipilot-mcp`: an MCP server exposing the same tools to Claude Code, Claude Desktop, Codex or Cursor.

> **Experimental.** The drivers use private Apple and hidden Android interfaces. This is development tooling; never ship it inside an app.

## Fork notice

Mobipilot is a renamed fork of [gesposito/mobile-agent](https://github.com/gesposito/mobile-agent). All of the design and the code are the original author's work; thank you for building it and releasing it under the MIT License. This fork only renames it, to avoid a clash with the original, and adds a CI build that publishes ready-made binaries, so that a machine installs them instead of compiling Rust. Upstream's own release flow is kept as it was (`.github/workflows/release.yml`).

## Install (prebuilt, no Rust needed)

Binaries for macOS on Apple silicon are built by CI and attached to each [release](https://github.com/BuiHung1612/mobile-agent/releases). With [`gh`](https://cli.github.com) signed in:

```sh
scripts/install.sh            # newest release into ~/.local/bin (BIN_DIR to change)
scripts/install.sh v0.1.0-alpha.1
```

The script checks the SHA-256 sum and installs `mobipilot`, `mobipilot-daemon` and `mobipilot-mcp`; the CLI starts the daemon it finds beside itself. Make sure `~/.local/bin` is on `PATH`.

Register the MCP server:

```sh
claude mcp add --transport stdio mobipilot -- ~/.local/bin/mobipilot-mcp
```

Other clients' entries (Codex, Claude Desktop, Cursor) are in [docs/reference.md](docs/reference.md#agent-surfaces).

### Requirements at run time

| Target | Needs |
|---|---|
| iOS Simulator, iPhone | macOS on Apple silicon, Xcode 26 or 27 (`xcode-select`) with a Simulator runtime |
| Android | `adb` from the Android SDK's platform-tools; an AVD for an emulator |

Linux is Android-only and has no prebuilt binary in this fork; build it from source.

## Cutting a release

CI (`.github/workflows/fork-release.yml`) builds on a pushed `v*` tag, or on a manual dispatch naming the tag, and uploads the tarball and its checksum to the release:

```sh
git tag v0.1.0-alpha.2 && git push origin v0.1.0-alpha.2
```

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
