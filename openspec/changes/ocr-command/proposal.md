# Proposal

## Why

A canvas, a game, a WebView or custom-drawn UI has no usable accessibility tree, and `snapshot` lists nothing to act on. `AGENTS.md` only said to "read the screenshot", which gives an agent the text but no position to tap.

## What Changes

- `mobipilot ocr [--level fast|accurate] [--region X,Y,W,H]` and the MCP tool `ocr` (read-only profile): take a screenshot of the target, read its text and answer each line with its box and center in device points, which `tap --points` takes as printed.
- Opt-in only: it is slower than a tree read and runs when called, never inside `snapshot`, `click`, `batch` expectations or any other command. There is no learning layer and no automatic fallback from `snapshot` to `ocr`; the agent decides.
- The engine is Apple's Vision framework, reached through the Objective-C runtime with `objc2`, so the daemon's host must be a Mac. It works for any target the daemon can screenshot. Off macOS the command fails with the new code `ocr_unavailable`; when Vision refuses an image, `ocr_failed`.
- With the same commit series: an on-demand CoreDevice screenshot is tried again when the phone is taking another one, CoreDevice errors read as text, and the CLI's wait for the daemon counts the default timeout (D8 to D10 of the design).

## Capabilities

`agent-cli` gains the `ocr` command; `mcp-server` gains the `ocr` tool. `skip_specs` is set: the deltas are the agent guide's text (`AGENTS.md`) and the commands' help.

## Impact

`crates/wire` (`Ocr`, `reply::Ocr`), `crates/cli` (command, output, the read timeout), `crates/daemon` (`ocr.rs`, the handler beside `screenshot`, the codes), `crates/mcp` (the tool), `crates/ios` (the busy retry, error text, the fakes), `AGENTS.md`, `crates/ios/README.md`, `crates/daemon/README.md`, CHANGELOG.
