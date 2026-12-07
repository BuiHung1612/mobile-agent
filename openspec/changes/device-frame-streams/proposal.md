# Proposal

## Why

Android devices on the agent's path and physical iPhones had no cheap change signal: the mirror polled screenshots. And on a Simulator, Safari's page was readable only through the accessibility tree, which describes web content poorly.

## What Changes

- Android: scrcpy's server (built from 4.1's protocol, run with 4.1 and 5.0.1), when a jar of it is installed (`MOBIPILOT_SCRCPY_SERVER`, `SCRCPY_SERVER_PATH`), streams video packets whose arrival is the change signal; no pixels are decoded and screenshots stay with the agent. `MOBIPILOT_ANDROID_FRAMES=off` disables it.
- iPhone: the phone as a CoreMediaIO/AVFoundation capture device, behind the macOS Camera permission; a thumbnail-cell comparison turns the lossy stream into a change signal. `MOBIPILOT_IOS_FRAMES=auto|camera|screenshots`, `MOBIPILOT_IOS_CAMERA_THRESHOLD`. Falls back to polling, recording why.
- Simulator: `get page` reads the visible Safari page (address, title, text) through the Web Inspector socket.

## Capabilities

`android-driver`, `ios-device-driver`, `simulator-driver` and `agent-cli` (`get page`). `skip_specs` is set: the deltas are the README's text.

## Impact

`crates/android` (`scrcpy`), `crates/ios` (`macos/camera.rs`, `frames.rs`), `crates/simulator` (`web`), `crates/wire`, `crates/cli`, `crates/mcp`, `crates/daemon`, README, CHANGELOG, THIRD-PARTY-NOTICES.
