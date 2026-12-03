# Proposal

## Why

An agent that tests a deep link today leaves the tool: `xcrun simctl openurl` or `adb shell am start -d`, then a `snapshot`, and on an iOS Simulator the first link of a scheme per install raises a SpringBoard alert, `Open in "<App>"?`, which the agent has to find and tap on its own. `open` launches an app by id and cannot carry a URL.

## What Changes

- `mobile-agent link <URL> [--app ID] [--no-confirm] [--timeout MS]`, the MCP tool `link` and `batch` entries: deliver the URL to the target, wait for the screen to settle, answer with the interactive listing and a verdict naming the app in front. `open` is unchanged.
- iOS Simulator: `-[SimDevice openURL:error:]` from the daemon's own process, as CoreSimulator's `simctl openurl` does, with no process spawned. The `Open in` alert is found in the tree and its confirming button tapped unless `--no-confirm`; the reply says whether it did (`confirmed`).
- Android: `am start -W -a android.intent.action.VIEW -d URL [-p PKG]` over the adb channel, the URL and package quoted for the device's shell.
- New code `no_handler`: nothing handles the URL (Android's `unable to resolve Intent`, an iOS scheme nobody registered, or no change on screen and no alert after the delivery); `invalid_argument` for a string that is no URL.

## Capabilities

`agent-cli` gains the `link` command; `mcp-server` gains the `link` tool. `skip_specs` is set: the deltas are the README's and the agent guide's text.

## Impact

`crates/wire`, `crates/cli`, `crates/daemon` (`AppControl::open_url`, the handler, the fake targets), `crates/simulator` (`Lifecycle::open_url`), `crates/mcp`, README, CHANGELOG.
