# Physical iPhones over Wi-Fi: state of the note

Research note for stages 1 and 2 of Wi-Fi support in `crates/ios`. It records what was measured on 2026-12-09 about reaching a physical iPhone without its cable, which routes exist, which one stage 1 takes, the question stage 1 left open (how the runner is reached) and stage 2's answer, design A, **implemented against fakes and not run on a phone** (see "Stage 2" below, and `ios-wifi-device-test.md` for the one session that runs it). Format follows `ios-device.md`; every claim is marked **[measured]** (observed on this host on the day), **[source]** (read in a source file, not run) or **[inferred]** (reasoned, not observed). Nothing in this note names a device, an address or an account: they appear as `<udid>`, `<ipv6 link-local>` and so on.

Reference host: macOS with Xcode, `idevice` =0.1.68 with this repo's features. Device: an iPhone SE (2020), iOS 18.5, cable unplugged, Finder's "Show this iPhone when on Wi-Fi" on, the phone on the same Wi-Fi as the Mac.

## Verdict for stage 1

- **Take usbmuxd's Network entries.** With the cable out, usbmuxd lists the phone once, with `ConnectionType` `Network`. The driver already speaks usbmuxd, so discovery, `devices`, `doctor` and the readiness probe work with no new dependency, no pairing step and no daemon of another kind. [measured]
- **Everything below the runner works through that entry.** Lockdown's `StartSession`, `CoreDeviceProxy` with the software tunnel and the RSD handshake all completed. [measured]
- **The runner was not reached in stage 1.** Its listener binds the device's loopback and the host reaches it with usbmuxd's `Connect`; that was not tried over Wi-Fi and is expected to fail. Stage 1 therefore failed an attach on a Wi-Fi-only device at once with `runner_needs_usb` rather than waiting for a refused connection. [inferred] Stage 2 removes that gate (below).
- **The runner was left unchanged in stage 1.** Exposing it beyond loopback is a security decision; stage 2 takes the one candidate that exposes nothing beyond the tunnel.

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

- **A. (implemented in stage 2, not verified on a phone: see "Stage 2")** **The runner listens on the tunnel's device-side address only, passed at launch.** The host puts the address in `runner_env`; the shim reads it and `agent_ios_start` binds it (and `Link::connect` goes through the tunnel's adapter instead of usbmuxd). No LAN exposure: the tunnel interface exists only for the host that opened it. Needs a shim and `agent-ios` change, a host change that connects through the tunnel's adapter (jktcp waits for each segment's acknowledgement, which `ios-device.md` measured as slow for bulk data; the runner's CBOR frames are small), and a measurement that an XCTest runner may bind on the tunnel interface and that the tunnel address is stable for the session. [inferred; nothing run]
- **B. Loopback listener plus a host-side forward over a DVT or RSD service, if one exists.** Keeps the runner untouched. It needs a service that forwards a device port to the host; the 80 services listed were not examined for one, and `idevice` implements none that does. [not verified]
- **C. Bind beyond loopback with a per-launch secret token.** The simplest change (bind `0.0.0.0` or `::`, send the token in the hello and refuse a connection without it). The listener is then reachable from the LAN for the session's life, and the protection is the token alone, which crosses the network unencrypted on that path. **Deliberately not chosen**: the runner's protocol injects taps, swipes, keys and text into the foreground app and reads its screen, so a listener beyond the tunnel is a remote-control vulnerability for every host on the network, and a token over cleartext TCP does not close it. [inferred]

Recommended order was to measure design A's two unknowns (a bind on the tunnel address by the runner process, and a connect from the host through the adapter) before anything else; stage 2 built it so that the user measures them in one session.

## What stage 1 did

- `discovery::device_entries` keeps one entry per UDID, the USB one when both exist, a Network one otherwise; other connection types are still dropped. With a cable in, the result is what it was.
- `DeviceInfo::connection`, and `transport` (`usb` or `wifi`) in the daemon's `devices` and `status` target entries and in `doctor`.
- An attach on a device whose only entry is Network failed with `runner_needs_usb`, before the tunnel and the disk image were touched. Stage 2 removes the gate and the error code.

## Stage 2: design A, implemented against fakes

Everything here is **[source]** or **[tested against fakes]**; nothing was run on a phone (the phone was off for the work). Each unverified link is marked and listed again at the end.

### What it does

- **Host, launch.** For a device whose usbmuxd entry is Network (`Target::runner_over_tunnel`), `runner::start` reads the open tunnel's two addresses (`TunnelEnds`, from `CoreDeviceProxy::tunnel_info()`: `server_address` is the device's end, `client_address` the host's) and passes `MOBIPILOT_RUNNER_BIND=<device end>` and `MOBIPILOT_RUNNER_PEER=<host end>` in `TestConfig::runner_env`, which `idevice` 0.1.68's `build_launch_env` merges into the runner's launch environment. The addresses are read after the leftovers' termination, which may reopen the tunnel, and before each start. A USB device gets no variable. [source; tested against fakes]
- **Host, connect.** `wait_hello` takes its connection from `Target::runner_stream`: `Tunnel::connect_port` (the `AdapterHandle`'s `connect_to_service_port`, which jktcp connects to the tunnel's device address) for a Network entry, `Link::connect` (usbmuxd's `Connect`) otherwise. A refused connection leaves the tunnel as it is and the poll goes on; the tunnel is not reopened inside it, since its addresses are what the runner bound. [source; tested against fakes]
- **Runner.** The shim reads the two variables with `getenv` and passes them to `agent_ios_start(port, bind, peer, &err)`. `agent_ios::listen_plan` validates: the value must parse as an IP address and be loopback, private, unique-local or link-local, never unspecified, multicast or public (so `0.0.0.0`, `::` and a Wi-Fi interface address are refused). Without `MOBIPILOT_RUNNER_BIND` it listens on `127.0.0.1:27183` as before. A refusal, or a bind that fails, fails the shim's test with the reason (`XCTFail`); the host's session log keeps the failure and the attach reports `runner_start_failed` with it. With a peer set, `server::start` closes a connection from any other address unread. [tested: unit tests and fakes; the shim compiled and linked unsigned for iOS]
- **Version.** `agent-ios/VERSION` is `0.3.0`. The host reads the installed runner's `CFBundleShortVersionString` from the installation proxy and, when a Wi-Fi start meets an older one (`ios::takes_bind`), replaces it with the bundle given or fails `runner_version_mismatch` naming both versions, instead of waiting for a hello that cannot come through the tunnel (an old runner listens on the loopback only). [tested against fakes]
- **`runner_needs_usb` is removed.** No case is left where only the cable works: the tunnel route is what an attach takes, and its failures are the existing ones (`runner_start_failed`, `runner_version_mismatch`, a hello timeout). If the device session shows the tunnel route cannot work, the cable-only gate returns as a one-line check in `Core::attach`.
- **Install.** The runner is installed through the installation proxy and AFC with `idevice`'s `install_package` over the `UsbmuxdProvider` built from the entry's device number, which for a Network entry is the Network number: no code differs. The tunnel route for the install was not built (the code has no seam for it: `Link::install` has one implementation over one provider). [not verified over Wi-Fi]

### Safety

- The listener binds one address, the tunnel's device end, never `0.0.0.0`, `::` or the Wi-Fi interface, and refuses at start any value that is not loopback, private, unique-local or link-local. The tunnel is a point-to-point link to the host that opened it.
- Defence in depth: the runner serves only the tunnel's host end (`MOBIPILOT_RUNNER_PEER`), so a peer with another source address on that interface gets a closed connection.
- The runner's protocol can inject input and read the screen, so exposure beyond the tunnel would be a vulnerability. Design C (bind beyond loopback plus a token) was deliberately not chosen. [inferred]
- `MOBIPILOT_RUNNER_PEER_CHECK=off` on the daemon leaves the peer variable out of the launch, to rule the peer check out when a Wi-Fi attach times out; the listener is then still the tunnel's address alone.

### Other steps of the attach that depend on USB

Read in the code, not run:

- **Camera frames.** The AVFoundation capture device exists for a cabled phone only. `camera::start` waits up to 4 s (`APPEARS_WITHIN`) for it, then the frame stream falls back to polled screenshots; over Wi-Fi every frame-stream start with `MOBIPILOT_IOS_FRAMES` unset or `auto` pays that wait. `MOBIPILOT_IOS_FRAMES=screenshots` skips it. Not changed. [source]
- **Disk image mount.** `ImageMounter` runs over the usbmuxd provider of the Network entry; a mount, which uploads the image, is slower over Wi-Fi if it is needed (a phone that was mounted over the cable keeps its image). [not verified]
- **Failure wording.** A phone that sleeps or leaves the Wi-Fi drops out of usbmuxd's listing, and the driver reports `Disconnected` with kind `unplugged`, "usbmuxd does not list it". The wording is about a cable; the recovery is the same. Not changed. [source]
- **Cable plugged in mid-session.** The USB entry wins, its device number differs, the slot is replaced and the runner's session stopped; the next attach takes the cable. [source]
- **The display stream's RTP/UDP and `devicectl`** are as before: the first is off by default (`capture::tests::the_display_stream_and_avfoundation_say_why_they_are_off`), the second is a fallback for the disk image that is transport-agnostic. [source]
- DVT, `dtuhidd`, screenshots and the test manager use the tunnel's services, as over USB; nothing else in `connect_target` or `attach` names USB. [source]

### What is not verified, in the order the device session meets it

1. Whether the XCTest runner process receives `runner_env` (`build_launch_env` merges it into the launch environment of the process `launch_and_authorize_test_runner` starts; `idevice` uses it for WebDriverAgent's port overrides, which is evidence it reaches the xctrunner, not that it reaches the test bundle's process through `getenv`). [inferred]
2. Whether the runner process may bind the tunnel's device-side address: the address is assigned to the device's tunnel interface by `CoreDeviceProxy`'s handshake on the host's connection; whether it exists as a local address for a process while the test manager's own, second CoreDeviceProxy connection is the one carrying the session, and whether both tunnels give the same device end, is not known. The runner binds the address of the host's tunnel and the host connects to it through that same tunnel, so a different address on the test manager's tunnel is no obstacle, a missing one is (`EADDRNOTAVAIL`, reported through `XCTFail`). [inferred]
3. Whether a connection from the host through the software tunnel reaches the listener, and whether the source address it arrives from is the tunnel's host end, which the peer check relies on (`PEER_CHECK=off` rules that out). [inferred]
4. Whether the installation proxy and AFC install the runner over the Network provider. [not verified]
5. Latency of a snapshot, a click and a screenshot through jktcp (one acknowledged segment at a time, MTU 16000) against the cable, tunnel stability over minutes, and across the phone's sleep and the Mac's network change. [not verified]
6. iOS versions other than 18.5 and phones other than the iPhone SE (2020). [not verified]

## Device session, 2026-12-10 (iPhone SE 2020, iOS 18.5, Wi-Fi only, no cable)

Design A, from a clean attach on the merged `measure`, runner 0.3.0 signed with a development team's wildcard profile and installed through the Network entry.

- **Items 1 to 4 above work.** The runner received `runner_env`, bound the tunnel's device-side address, the host reached it through the software tunnel, and the installation proxy and AFC installed it over the Network provider. `status` showed `runner ready, 0 restarts`, a tunnel of 80 services opened in 0.3 to 1.1 s, and usbmuxd listed only a `Network` entry. [measured]
- **Stability, short:** 30 loops of `press home`, `open` Settings and `snapshot` (90 commands), 0 failures, 0 runner restarts. [measured, one phone, about 3 minutes]
- **Latency over Wi-Fi:** `press` median 105 ms (p90 151, max 417); `open` median 1003 ms (p90 1448, max 3781); `screenshot` 1.2 to 7 s (3 samples, one 20 s failure after a long idle). [measured] `snapshot` median 6 ms is mostly the daemon's cached listing and says nothing about a tree read over Wi-Fi. [measured, not comparable]
- **Cold start after a long idle:** the first three commands failed or stalled (`press` timeout at 22 s, `open` `not_trusted` at 16 s, `snapshot` 14.7 s), then everything worked. Likely the phone had slept; not checked. [inferred]
- **Not verified:** that port 27183 is closed to the LAN (a `nc` probe read closed, but the lockdown port used as a control also read closed, so the probe proves nothing); sleep and roaming; the cable comparison; frames (screenshots only); other iOS versions and models.
- **Signing note.** A personal team had no profile for `dev.mobipilot.runner`; the build used another team's wildcard profile that lists the phone. Duplicate keychain certificates of the same name make `build.sh` fail with "ambiguous" (it matches by name).

### Cable against Wi-Fi, same session, same 30-loop script (`press home`, `open` Settings, `snapshot`)

| | Cable (usbmuxd listed USB and Network, driver chose USB) | Wi-Fi only |
|---|---|---|
| `press` median | 85 ms (p90 86) | 105 ms (p90 151) |
| `open` median | 725 ms (p90 1098) | 1003 ms (p90 1448) |
| `snapshot` | 533 ms (a real tree read) | 6 ms (daemon cache; p90 569) |
| `screenshot` | median 94 ms, one 10 s outlier (5 samples) | 1.2 to 7 s, one 20 s failure (3 samples) |
| tunnel opened in | 106 ms | 322 to 1124 ms |
| cold attach | about 3.7 s | 11.4 s (runner hello 7.5 s) |
| failures, runner restarts | 0, 0 | 0, 0 (after the first cold commands) |

- **USB regression: none.** The cable path attached, ran 90 commands and kept the runner at 0 restarts after stage 2. [measured]
- **Wi-Fi costs about 25 to 40% on `press` and `open`,** inside the 3x bound the device checklist set. [measured, one phone, one app, about 3 minutes per path]
- **Cable removed, fresh attach:** the phone appeared as `wifi`, attached and took 5 commands without a daemon restart. [measured] **A live switch** (cable pulled while a daemon was attached) was not tested. [not verified]

## Sources

Stage 2 added `crates/ios/src/{runner,macos/runner,macos/tunnel,macos/driver,macos/fake,macos/fake_runner}.rs`, `agent-ios/src/{lib,server}.rs` and `agent-ios/shim/Runner.m`, and `idevice` 0.1.68's `src/services/core_device_proxy.rs` (`tunnel_info`, `create_software_tunnel`), `src/tunnel.rs` (`TunnelInfo`) and `src/services/dvt/xctest/mod.rs` (`TestConfig::runner_env`, `build_launch_env`).

All measurements are this host's, 2026-12-09. Source reads: `crates/ios/src/discovery.rs`, `crates/ios/src/macos/{host,runner,driver}.rs`, `agent-ios/src/{lib,server}.rs`, `agent-ios/shim/Runner.m`, and `idevice` 0.1.68's `src/services/dvt/xctest/mod.rs`.
