# Settle quiescence signals (spike, desk study)

Question: the settle floor is the quiet window, 200 ms by default (`DEFAULT_QUIET_WINDOW`), counted from the last tree change, frame change or injected input (`Mirror::settle`). Does iOS (Simulator) or Android offer a cheaper "the app is idle" signal than watching frames and re-reading the tree?

Status: desk study from this repository's code and its research notes plus public API knowledge. Nothing below was run against a device, except the fill timings in Setup. Claims marked (unverified) need a measurement before anyone builds on them.

## Setup

What the settle costs today, measured on the iOS 26.5 Simulator (iPhone 17 Pro Max), Micelle dev app, `fill` into the Search field, release build, N=30 per row:

| Step of `fill` + delta (before the fill-speed change) | Time |
| --- | --- |
| empty the field, wait for the replica to show it empty | 40 ms + 50 to 360 ms |
| keys, React Native cadence 60 ms per gap | 290 to 380 ms |
| read-back hold (quiet window after the last key) | 280 to 300 ms |
| settle after the action (quiet window from the app's last change) | 200 ms |
| second settle, quiet 400 ms, after a "full" delta | +200 ms |

So about 400 ms of a 1.5 s `fill` is settle waiting, and 200 ms of the 400 is the floor this spike asks about.

## Candidates

### iOS Simulator

1. **XCTest quiescence (`XCUIApplicationProcess waitForQuiescenceIncludingAnimationsIdle:`, `XCAXClient_iOS waitForQuiescenceOnAllForegroundApplicationsAsPreEvent:`).** XCTAutomationSupport / XCUIAutomation private selectors that wait for the app's main run loop to idle with no animations pending. The Simulator path of this codebase has no XCTest runner: it reads the tree through its own reader (`crates/simulator/src/macos/reader.rs`) and injects HID through dtuhidd. Only the physical iPhone path has a runner (`agent-ios/shim/Runner.m`), and it replaces exactly these selectors with no-ops (S10, `docs/research/ios-device.md`), because the wait is slow and unbounded on apps with perpetual animations (React Native spinners, Lottie, a blinking caret). Calling it from here would mean hosting an XCUITest runner on the Simulator, which this codebase avoids on the Simulator (the reader and dtuhidd replace it) and which would add an attach step and a process (unverified cost). Floor: XCTest's own idle is 0 ms for a still app but it polls the run loop and animation count with its own ~100 ms heuristics (unverified), and it returns `false` or times out on apps that never idle.
2. **CADisplayLink / `CALayer` animation count inside the app.** The signal is the right one (no running `CAAnimation`, no display-link callbacks), but it lives in the app's process. It needs code injected into the target (DYLD insert on a Simulator is possible, `DYLD_INSERT_LIBRARIES` through `simctl launch`), which breaks "attach to a running app" and the rule that the agent changes nothing in the app. Not for a general tool.
3. **Run-loop observer through the reader.** The reader already lives in the app's process on the Simulator (it answers the tree reads). Adding a `CFRunLoopObserver` on `kCFRunLoopBeforeWaiting` plus a count of `CATransaction` commits would give "main thread asleep since T" cheaply: a quiescence timestamp the daemon reads in the same XPC reply as a tree read. This is the only iOS option that is cheap and bounded. Caveat: a main thread asleep says nothing about work queued on other threads or timers about to fire (React Native's JS thread, network). It tells "UI is not drawing", which the frame hash already tells without code in the app. Expected gain: none over frames (unverified); it only replaces the 200 ms wait if idleness is trusted without a quiet window, which loses the "effect comes 273 ms later" cases the settle's 200 ms exists for (see `settle_after` in `handlers/view.rs`).

### Android

1. **`UiAutomation.waitForIdle(idleTimeoutMillis, globalTimeoutMillis)`.** Public API, available to the agent's `app_process` shell identity. It returns once no accessibility event arrived for `idleTimeoutMillis`: it is the same quiet-window idea, implemented on accessibility events, not a quiescence probe. The agent already does that: `EventHub.waitIdle` in `agent-android/src/dev/mobileagent/agent/Events.kt`, quiet window by default 500 ms bound, with `idle_ms` logged per request. No gain.
2. **`Choreographer` frame callbacks / `FrameMetrics` / `dumpsys gfxinfo framestats`.** A frame timeline shows whether the app drew; `Choreographer.postFrameCallback` only works in the app's own process. From the host, `gfxinfo framestats` is a poll of the shell (50 to 100 ms per call, unverified), no cheaper than the frame stream the emulator and scrcpy paths already give. Not better than frame-change detection.
3. **`MessageQueue.IdleHandler` / `Looper.getQueue().isIdle()`.** In-process only, same objection as CADisplayLink: needs code in the app.
4. **`am`/`dumpsys activity` "idle" and `InputDispatcher` state.** `dumpsys input` reports whether the app consumed the last input event (ANR tracking); it is an input-latency signal, not UI quiescence.

## Verdict

- No platform signal exposes "the app will not change again" cheaper than watching the tree and frames for a quiet window. The platform idle calls are either in-process, unbounded on apps with continuous animation, or the same quiet-window heuristic on events the agent already consumes.
- The floor is a correctness margin, not overhead: effects that arrive 273 to 275 ms after the last frame were measured (see `settle_after`). A cheaper idle signal can only skip the wait on screens where it is provably quiescent, and none of the candidates proves that.

Recommendation: **don't** build an XCTest or in-app quiescence probe. **Try with a flag** only the cheap, local ideas that keep the quiet window as the final word:

1. Count the quiet window from the last event instead of from a settle call's start where it is not already (the read-back hold in `fill` already covers the typed text; the settle that follows re-waits for changes the hold saw). The fill-speed change took this where safe.
2. Allow `--quiet 100` for known-static screens, an agent decision, already possible with `wait --settle --quiet`.
3. If a measurement later shows the Simulator reader can report "main run loop asleep since T", test it as a hint that shortens the window to 100 ms while it is asleep, behind `MOBILE_AGENT_SETTLE_HINT=1`, and compare lost-effect rates on the settle bench before any default.

## Risks and private-API caveats

- `XCUIApplicationProcess`, `XCAXClient_iOS` and the `_XCT_` calls are private; names changed between Xcode releases (S10 found `waitForQuiescenceIncludingAnimationsIdle:` gone in Xcode 27 and two replacements). Anything built on them breaks on an Xcode update.
- In-app signals need code in the target app or injection into it; both change the app under test.
- Apps with a perpetual animation never reach quiescence by any of these signals, so a fallback to the quiet window is required anyway: the floor stays.
