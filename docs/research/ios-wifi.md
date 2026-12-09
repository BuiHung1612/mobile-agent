# Physical iPhones over Wi-Fi: state of the note

Research note for stage 1 of Wi-Fi support in `crates/ios`. It records what was measured on 2026-12-09 about reaching a physical iPhone without its cable, which routes exist, which one stage 1 takes, and the question stage 1 leaves open: how the runner is reached. Format follows `ios-device.md`; every claim is marked **[measured]** (observed on this host on the day), **[source]** (read in a source file, not run) or **[inferred]** (reasoned, not observed). Nothing in this note names a device, an address or an account: they appear as `<udid>`, `<ipv6 link-local>` and so on.

Reference host: macOS with Xcode, `idevice` =0.1.68 with this repo's features. Device: an iPhone SE (2020), iOS 18.5, cable unplugged, Finder's "Show this iPhone when on Wi-Fi" on, the phone on the same Wi-Fi as the Mac.

## Verdict for stage 1

- **Take usbmuxd's Network entries.** With the cable out, usbmuxd lists the phone once, with `ConnectionType` `Network`. The driver already speaks usbmuxd, so discovery, `devices`, `doctor` and the readiness probe work with no new dependency, no pairing step and no daemon of another kind. [measured]
- **Everything below the runner works through that entry.** Lockdown's `StartSession`, `CoreDeviceProxy` with the software tunnel and the RSD handshake all completed. [measured]
- **The runner is not reached.** Its listener binds the device's loopback and the host reaches it with usbmuxd's `Connect`; that was not tried over Wi-Fi and is expected to fail. Stage 1 therefore fails an attach on a Wi-Fi-only device at once with `runner_needs_usb` rather than waiting for a refused connection. [inferred]
- **The runner is left unchanged.** Exposing it beyond loopback is a security decision that is not made; the candidates are at the end.

## What was measured

- **`ListDevices` with the cable out:** one entry, `ConnectionType` `Network`, the usbmuxd device number 2, an `InterfaceIndex`, an IPv6 link-local address, and a service name ending `-supportsRP-24._apple-mobdev2._tcp.local.` [measured]
- **`ListDevices` with the cable in:** two entries for the same UDID, a USB one (number 1) and the Network one (number 2). [measured]
- **Through the Network entry,** with an out-of-tree spike that used the same `idevice` and features as the driver: [measured]

  | Step | Time | Result |
  |---|---|---|
  | lockdown `StartSession` with the host's pairing record | 100 to 238 ms | session started |
  | `CoreDeviceProxy` handshake and software tunnel | 215 to 262 ms | tunnel up, MTU 16000 |
  | RSD handshake | 90 to 100 ms | 80 services, among them `com.apple.dt.testmanagerd.remote`, `com.apple.instruments.dtservicehub` and `com.apple.coredevice.appservice` |

- **Side effects:** `devicectl`, `remoted` and `remotepairingd` were undisturbed while the spike ran. [measured]
- **Comparison:** over USB, `CoreDeviceProxy` and the RSD handshake together took 60 ms at p50 in spike S9 (`crates/ios/src/model.rs`, `TunnelStatus::opened_in`); over Wi-Fi they took about 305 to 362 ms together (215 to 262 plus 90 to 100), several times as long, though two different phones and iOS versions. One phone, one network, a few runs; no distribution. [measured, small sample]

## What was not verified

- **The runner over Wi-Fi.** Not started, not connected. Whether usbmuxd's `Connect` to the device's loopback port is refused over a Network entry was not tried. [not verified]
- **The installation proxy and AFC over the Network entry** (the driver uses them through usbmuxd for the runner's install, which is faster than through the tunnel). Not tried. [not verified]
- **DVT, the test manager, `dtuhidd`, screenshots and frames over the Wi-Fi tunnel.** The RSD lists their services; no call was made, so latency, throughput and drops over Wi-Fi are unknown. The display stream's RTP/UDP and the camera path need the cable (the camera path needs a cabled phone [source: `docs/reference.md`]). [not verified]
- **Sleep and roaming.** A phone's Wi-Fi sync listing can disappear when it sleeps or the Mac's network changes; no long run, no sleep, no second network. [not verified]
- **iOS 17.4 to 18.4, iOS 26 and other models.** One device and version. [not verified]
- **Two Macs, or the Mac and Xcode on one phone at once.** [not verified]

## Options considered

1. **usbmuxd Network entries (chosen for stage 1).** The entry exists when Finder's Wi-Fi sync is on and the phone is paired; it is what `idevice`'s `UsbmuxdProvider` already takes by device number. Costs: a one-time per-phone user setting (Finder, over a cable once); the phone must be awake and on the same network; a link-local IPv6 address makes it same-subnet only. [measured for discovery to RSD]
2. **mDNS and RemotePairing with `idevice`'s `remote_pairing` feature.** `_remotepairing._tcp` and the `supportsRP` mark in the service name suggest the phone also advertises RemotePairing, which Xcode uses for "Connect via network" without usbmuxd's help. It would need the feature compiled in, a pairing flow that the user approves on the phone, a key store of our own, and mDNS browsing; it gives its own tunnel, not usbmuxd's. Not tried. [inferred]
3. **`devicectl` bootstrap.** `devicectl` already reaches a network-paired phone through CoreDevice, which could start the tunnel or the runner. The driver treats `devicectl` as a fallback for the disk image only, and its output is a process per call, with Xcode's version coupling. Not tried. [inferred]
4. **`remoted`'s tunnel.** macOS's `remoted` holds a tunnel to a network-paired phone for CoreDevice. Reaching it means using a private interface of a system daemon; not measured, and the least stable of the four. [inferred]

## The open question: the runner

agent-ios listens on the device's loopback only (`agent-ios/src/lib.rs`, `agent_ios_start` binds `Ipv4Addr::LOCALHOST`; `agent-ios/shim/Runner.m` passes the constant port 27183) and the host reaches that listener with `Link::connect`, usbmuxd's `Connect` to the device's loopback port (`crates/ios/src/macos/host.rs`). usbmuxd's `Connect` to a Network entry opens a connection to the device's network address, where a loopback-only listener is not reachable. [inferred from the code, not run]

What the code does tell us, for the designs below:

- **The runner is launched by the test manager.** `UsbTestManager::start` in `crates/ios/src/macos/runner.rs` builds a `TestConfig` from the installation proxy and hands it to `idevice`'s `XCUITestService::run`. [source]
- **`TestConfig` has `runner_env: Option<Dictionary>` and `runner_args: Option<Vec<String>>`,** merged into the runner's launch environment and arguments by `build_launch_env`; today the driver sets neither. `idevice`'s own WebDriverAgent support reads port overrides out of `runner_env`. [source]
- **The runner takes its port from a compile-time constant,** `kAgentPort = 27183` in `Runner.m`, and its address from `Ipv4Addr::LOCALHOST` in `agent_ios_start`. It reads no environment variable and no argument today; the shim is Objective-C, so `getenv` or `NSProcessInfo` is available to it. [source]
- **The host knows the tunnel's device-side address before the runner starts,** since the tunnel is opened first (`connect_target`), and RSD's address is part of the handshake. [source]

Candidate designs:

- **A. The runner listens on the tunnel's device-side address only, passed at launch.** The host puts the address in `runner_env`; the shim reads it and `agent_ios_start` binds it (and `Link::connect` goes through the tunnel's adapter instead of usbmuxd). No LAN exposure: the tunnel interface exists only for the host that opened it. Needs a shim and `agent-ios` change, a host change that connects through the tunnel's adapter (jktcp waits for each segment's acknowledgement, which `ios-device.md` measured as slow for bulk data; the runner's CBOR frames are small), and a measurement that an XCTest runner may bind on the tunnel interface and that the tunnel address is stable for the session. [inferred; nothing run]
- **B. Loopback listener plus a host-side forward over a DVT or RSD service, if one exists.** Keeps the runner untouched. It needs a service that forwards a device port to the host; the 80 services listed were not examined for one, and `idevice` implements none that does. [not verified]
- **C. Bind beyond loopback with a per-launch secret token.** The simplest change (bind `0.0.0.0` or `::`, send the token in the hello and refuse a connection without it). The listener is then reachable from the LAN for the session's life, and the protection is the token alone, which crosses the network unencrypted on that path. That is the security decision that is not made. [inferred]

Recommended order if the question is taken up: measure design A's two unknowns (a bind on the tunnel address by the runner process, and a connect from the host through the adapter) before anything else; it is the only design that adds no listener outside the tunnel. The decision is not part of stage 1.

## What stage 1 does

- `discovery::device_entries` keeps one entry per UDID, the USB one when both exist, a Network one otherwise; other connection types are still dropped. With a cable in, the result is what it was.
- `DeviceInfo::connection`, and `transport` (`usb` or `wifi`) in the daemon's `devices` and `status` target entries and in `doctor`.
- An attach (anything that installs, starts or talks to the runner) on a device whose only entry is Network fails with `runner_needs_usb`, before the tunnel and the disk image are touched. Install, launch and terminate through the tunnel's services are not blocked, and were not run over Wi-Fi. [not verified]

## Sources

All measurements are this host's, 2026-12-09. Source reads: `crates/ios/src/discovery.rs`, `crates/ios/src/macos/{host,runner,driver}.rs`, `agent-ios/src/{lib,server}.rs`, `agent-ios/shim/Runner.m`, and `idevice` 0.1.68's `src/services/dvt/xctest/mod.rs`.
