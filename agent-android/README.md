# agent-android

The resident Android agent: a Kotlin program compiled into a single `classes.dex`,
pushed to `/data/local/tmp` and started with `app_process` as the shell user, so
nothing is installed on the device (design D2). It serves the device protocol of
`crates/protocol` on an abstract Unix socket; the entry point also prints the
version banner described below.

## Layout

```
agent-android/
  VERSION                  agent version, compiled into the banner and the hello
  build.sh                 kotlinc + R8 build, no Gradle
  agent.pro                R8 keep rules
  test.sh                  on-device smoke test
  codec-test.sh            golden cross-check of the codec against crates/protocol, then the checks of unit-test/
  codec-test/              the Kotlin side of that cross-check
  unit-test/               checks of agent code that calls no platform API, on the host JVM
  host-tests/              Rust tests that drive the agent on a device (own Cargo workspace)
  src/dev/mobipilot/agent/
    Main.kt                entry point that app_process calls, options
    Server.kt              abstract-socket server, peer check, request dispatch
    Session.kt             one host connection: handshake, requests, deadlines, events, liveness
    Errors.kt              the structured errors the agent sends
    codec/                 the protocol codec, byte for byte the same frames as crates/protocol
      Protocol.kt          versions, limits, kinds, methods, codes, flags
      Messages.kt          message classes
      Codec.kt             encoder and decoder of every message
      CborWriter.kt        CBOR writer (preferred serialization, definite lengths)
      CborReader.kt        strict CBOR reader
      Frames.kt            32-bit length-prefixed framing
  out/   (git-ignored)     gen/BuildConfig.kt, classes/, dex/classes.dex, d8.log
  dist/  (git-ignored)     mobipilot-android.jar
```

The codec under `codec/` is shared with `codec-test.sh`, which checks that it
writes and reads the golden frames of `crates/protocol/golden` byte for byte;
the agent uses it unchanged for every frame it sends and receives. The same
script compiles the agent sources that call no platform API, which it lists
(`KeyboardArea.kt`, `Stacking.kt`, `Levels.kt`), with the checks under `unit-test/`, and runs
each on the host JVM; `just codec-test` runs it with `--host-only`.

## Requirements

- A JDK 17 or newer with `java` and `jar` on PATH (tested with Temurin 21).
- The Kotlin compiler, `kotlinc` (tested with 2.4.20).
- An Android SDK at `ANDROID_HOME`, default `$HOME/Library/Android/sdk`, with
  `platforms/android-36` and a `build-tools` package (tested with 36.0.0), plus
  `platform-tools/adb` for the smoke test.

## Building the dex without Gradle

`./build.sh` runs four steps:

1. **Version constant.** `VERSION` must hold one semantic version. It becomes
   `const val VERSION` in the generated `out/gen/dev/mobipilot/agent/BuildConfig.kt`.
2. **Compile.**
   `kotlinc -jvm-target 17 -no-jdk -no-reflect -Werror -classpath $ANDROID_HOME/platforms/android-36/android.jar -d out/classes <sources>`.
   `-no-jdk` takes the host JDK off the compile classpath, which leaves
   `android.jar` as the only platform API. As a result, a call to a JDK-only API
   such as `java.lang.ProcessHandle` fails to compile instead of failing on the
   device. `-no-reflect` keeps kotlin-reflect out of scope because the dex does
   not include it. `-Werror` follows the workspace rule that warnings fail
   validation.
3. **Shrink and dex.**
   `java -cp build-tools/<v>/lib/d8.jar com.android.tools.r8.R8 --release --min-api 26 --lib android.jar --classpath annotations-13.0.jar --pg-conf agent.pro --output out/dex <each .class file> kotlin-stdlib.jar`.
   R8 ships in the same jar as d8. It keeps what `agent.pro` names, the entry
   point `app_process` calls by reflection, and whatever that reaches; every
   other reflective call in the agent targets framework members, which live
   in the library jar and are never renamed or removed. Names are kept
   (`-dontobfuscate`) so stack traces and `internal` errors stay readable. The
   stdlib refers to JetBrains annotations, so the Kotlin home's
   `annotations-13.0.jar` goes on R8's classpath. R8 accepts class files and
   archives but not directories, so each class file is passed on its own; the
   stdlib is shrunk in, so the jar needs nothing else on the device's class
   path. The build fails if the output is more than one dex file. `SHRINK=0
   ./build.sh` dexes everything unshrunk with `d8 --release` instead.
4. **Package.** `jar --create --no-manifest` makes `classes.dex` the only member
   of `dist/mobipilot-android.jar`. `app_process` accepts that jar on
   `CLASSPATH`.

Progress goes to stderr. The last two lines on stdout are the jar path and the
dex size:

```
/…/agent-android/dist/mobipilot-android.jar
classes.dex 126288 bytes
```

Tool resolution:

- **d8 and R8.** Taken from the newest `$ANDROID_HOME/build-tools/*`, never
  from PATH. The SDK's cmdline-tools and Homebrew ship their own releases.
- **kotlinc, `kotlin-stdlib.jar` and `annotations-13.0.jar`.** All come from one Kotlin home, so the
  compiler and the dexed stdlib always match. The home is `KOTLIN_HOME` if set.
  Otherwise it is the install behind `kotlinc` on PATH, with symlinks resolved;
  a mise shim is resolved with `mise which kotlinc`.

### Kotlin metadata diagnostics

The D8 in build-tools 36.0.0 (8.10.9) reads Kotlin metadata up to version 2.2.0,
but Kotlin 2.4.20 writes version 2.4.0. That D8 therefore reports diagnostics for
almost every stdlib class: about three per class, over 2,800 per build. It still
exits 0 and produces a working dex. Only kotlin-reflect reads this metadata, and
the agent does not include it. `build.sh` saves d8's full output to
`out/d8.log`, prints a one-line count of these diagnostics, and shows every other
diagnostic in full. A D8 that knows the newer metadata stops reporting them:
D8 9.4.14 reports nothing for the same input.

## Launching with app_process

```sh
adb push dist/mobipilot-android.jar /data/local/tmp/mobipilot-android.jar
adb shell CLASSPATH=/data/local/tmp/mobipilot-android.jar app_process /data/local/tmp dev.mobipilot.agent.Main --version
```

`app_process` is the platform's launcher for Java programs; the device's own
`monkey` and `uiautomator` commands are scripts that exec it. Given a class name,
it starts an ART runtime with `CLASSPATH` as the system class path, loads the
class from the jar's `classes.dex`, and calls its static `main(String[])`. The
`/data/local/tmp` argument fills app_process's parent-directory slot, which it
ignores.

Started through `adb shell`, the process runs as the `shell` user (uid 2000).
It installs no package, uses no instrumentation and shows no prompt. It ends
when `main` exits. `Main` calls `exitProcess` so that the process also ends if
platform code has started non-daemon threads.

## Banner contract

- `--version`, or no arguments: prints exactly one line to stdout and exits 0.
  The line is `mobipilot-android <version> protocol=<n>`, for example
  `mobipilot-android 0.4.3 protocol=1`. `<version>` is the content of
  `VERSION`. `<n>` is the codec's `Protocol.VERSION`, the revision of the
  host-agent wire protocol, currently 1.
- `serve` without `--socket NAME`, or with an unknown option: prints a usage
  line to stderr and exits 2.
- Any other first argument: prints `unknown argument` to stderr, nothing to
  stdout, and exits 2.

adb's shell protocol v2, available since Android 7, returns stdout, stderr and
the exit status separately, so the host can check all three.

## Versions

`VERSION` holds the agent's version. `build.sh` compiles it into the banner
and the hello (`mobipilot-android <VERSION>`); `test.sh` and the host
tests read it from the file and name no version of their own; the driver
compiles it in as the version it deploys (`AGENT_VERSION` in
`crates/android`). The version is not what tells two builds apart: the
driver names each jar by a digest of its bytes (`AgentJar::build`, the
first 12 hex digits of an xxh3 digest), carries that build in the socket
name and in the record of every agent it starts, and reuses a running agent
only when it was started from the same build. An agent started from a jar
with other bytes is therefore replaced whether or not the version changed
(`crates/android/README.md`, Agent deployment). A version says what its
builds have in common:

| Version | Builds |
|---|---|
| 0.4.3 | From task 10.3 on. They behave as 0.4.2 builds do on Android 10 and later, and also serve Android 8.0 to 9, which 0.4.2 and earlier builds could not; only 8.1 has run (`Levels.kt`): before Android 9 a windows change is reported as a state change naming no window, where those builds called `AccessibilityEvent.getWindowChanges`, which Android 8.1 lacks, and ended at the first windows change; before Android 10 a node's scroll semantics leave out the page actions, which those builds read in a static initializer and so failed every snapshot with `internal` and a `NoSuchFieldError`; and where the accessibility client keeps one node cache for the process instead of one per connection, as Android 8.1's does, an eviction clears that cache, where those builds found no cache and evicted nothing, so a Compose window, which sends no events, was read again from the cache. To the driver, an agent reporting 0.4.2 is another version. |
| 0.4.2 | From task 10.28 on. They behave as 0.4.1 builds do, except that their snapshots flag `on_top` (node flag bit 14) each node drawn after every sibling its bounds overlap, by the order the platform reports a parent draws its children in, a flag 0.4.1 and earlier builds never set (Nodes drawn over their siblings, below). To the driver, an agent reporting 0.4.1 is another version. |
| 0.4.1 | From task 10.25 on. They behave as 0.4.0 builds do, except that from Android 11 their snapshots give an input-method window the box around the pieces of its touchable region that hold its nodes visible to the user, where 0.4.0 and earlier builds give it the box around the whole region: on the API 36 emulator Gboard's floating toolbar reads as (21, 898) to (169, 1588) pixels, the toolbar, and not as (0, 898) to (1080, 2400), the box around the toolbar and the navigation bar strip the input method draws (Input-method windows, below). To the driver, an agent reporting 0.4.0 is another version. |
| 0.4.0 | From task 10.16 on. They behave as 0.3.0 builds do, and also honor the swipe request's `rest_ms`, resting the pointer at the end of the swipe and moving it one pixel on before it lifts, which 0.3.0 and earlier builds skip, lifting the pointer moving. To the driver, an agent reporting 0.3.0 is another version. |
| 0.3.0 | From task 10.11 to the last one before task 10.16. They behave as 0.2.1 builds do, and also advertise the `bounds` capability, answer `bounds` probes (their trace line is `trace bounds`) and honor the snapshot request's `evict`, which 0.2.1 and earlier builds skip, reading with their cache. Their snapshots flag a window the platform draws away from where its layout puts it `transformed`, a window flag earlier builds never set. To the driver, an agent reporting 0.2.1 is another version. |
| 0.2.1 | From the agent of task 10.9 on. Their snapshots carry what 0.2.0 snapshots carry; the difference is in how a read behaves. A read spends at most 100 ms on retries of children whose fetch throws, a walk that finds a child's parent gone or changed starts again from the window roots, and a Compose re-read yields to a snapshot or resync request, so that a tap taking a screen away mid-walk does not hold a snapshot past its deadline, as it can on 0.2.0. The snapshot trace line adds `queued_ms` and `restarts`. To the driver, an agent reporting 0.2.0 is another version. |
| 0.2.0 | From the agent of task 4.11 to the last one before task 10.9, numbered anew so that the version alone says that their snapshots carry the window metadata of task 3.6 (`emits_events`, `owner`, `modal`) and the nodes' scroll semantics. To the driver, an agent reporting 0.1.0 is another version. Builds from task 3.7 on honor the snapshot request's `evict_event_less`, which earlier 0.2.0 builds skip, reading with their cache. |
| 0.1.0 | Every build from the banner-only agent of task 1.5 to the agent of task 4.11, both sides of task 3.6 included: 0.1.0 builds differ in what their snapshots carry, and only the driver's build digest tells them apart. |

## Serving the protocol

```sh
adb shell MOBIPILOT_TOKEN=<token> CLASSPATH=/data/local/tmp/mobipilot-android.jar \
  app_process / dev.mobipilot.agent.Main serve --socket <name>
```

- **Socket.** The agent listens on the abstract Unix socket `<name>`, which
  the host chooses per launch, and never on TCP. The host reaches it as the
  adb server service `localabstract:<name>` after `host:transport:<serial>`
  (design D3), so no forward rule exists. Once listening the agent prints
  `ready socket=<name> pid=<pid> uid=<uid> protocol=1 capabilities=0x<bits>`
  on stdout, and `ps` lists it as `mobipilot <name>`.
- **UI automation.** Before listening the agent takes the UI automation role
  as `uiautomator` does (design D2): a reflective `UiAutomationConnection`
  handed to the hidden `UiAutomation(Looper, IUiAutomationConnection)`
  constructor and `connectWithTimeout` with
  `FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES`, so a screen reader keeps
  running. It then sets `FLAG_RETRIEVE_INTERACTIVE_WINDOWS` and waits up to
  `--window-wait-ms` (default 2000) for an active window, since the window
  list is empty or partial for up to 55 ms after the flag is set. The ready
  line reports `ownership=held connect_ms=<ms> window_wait_ms=<ms> windows=<n>
  active=<package> forced=<name:pid or ->`. The role is released by `shutdown`
  and by any exit.
- **Conflict.** When the platform refuses the role (`already registered!`,
  which names only a binder proxy), the agent retries for 2 s, so a
  short-lived holder such as `uiautomator dump` passes. Then it infers the
  likely holder from `ps -A` (where `app_process` programs show the names they
  gave themselves: `uiautomator`, `mobipilot <socket>`, `am instrument`,
  and the servers of Appium, openatx, Maestro and agent-device) and from the
  running instrumentations in `dumpsys activity processes`, prints
  `conflict pid=<pid> holder=<name> holder_pid=<pid> message=<text>` naming
  it, and exits with status 3 without listening. For example:
  `conflict pid=4711 holder=uiautomator holder_pid=4702 message=UI automation
  is held by another process, likely uiautomator (pid 4702: uiautomator); stop
  it, or run the agent with --force to take the role over`.
- **Force.** With `--force` the agent stops the known holders in that order,
  SIGKILL for a process the shell user may signal and `am force-stop` for an
  app or instrumentation, retrying the role after each, and reports which one
  it stopped (`forced=uiautomator:4702` and the `ready` lifecycle event). It
  never stops a process it cannot identify as an automation client; if only
  such processes remain, it reports the conflict.
- **Peer check.** Every connection's `SO_PEERCRED` uid must be 2000, the uid
  adbd and `adb shell` run as, or the agent's own uid; any other peer is
  closed before a byte is sent and logged as `refused peer uid=<uid> pid=<pid>`.
- **Token.** `MOBIPILOT_TOKEN` in the environment is the per-launch token.
  It stays out of the process listing and travels in the hello, where the
  host's session refuses a token other than the one it started the agent with
  (`token_mismatch`).
- **Handshake.** The agent speaks first: its hello offers versions `[1]`, its
  capabilities, a 16 MiB frame limit and `mobipilot-android <VERSION>`.
  It advertises tree reads, input injection, screenshots, change events,
  direct text setting and bounds probes, but not frame streaming, which the
  emulator's controller serves (design D7). A hidden member this build
  cannot find on a device costs its capability rather than the attach: the
  hello leaves it out and a `warning` lifecycle event names what was lost.
  After the welcome it sends a `ready` lifecycle event. A welcome refusing
  the connection with `version_mismatch` makes the agent exit, so a host that
  needs another version replaces it; any other refusal only closes that
  connection.
- **Requests.** A request id already in flight closes the connection as a
  protocol error; an unknown method is answered with `unknown_method`, a
  method whose capability the hello did not advertise with
  `capability_missing`. A request whose deadline passes is answered with
  `deadline_exceeded`, its work is cancelled and its late answer dropped. A
  response over the negotiated frame size is replaced by a `frame_too_large`
  error naming the limit and the request, as is an oversized request, whose
  payload is dropped as it arrives.
- **Tree reads.** `snapshot` walks every interactive window from
  `getWindows()`, top-most first, breadth first with
  `FLAG_PREFETCH_DESCENDANTS_BREADTH_FIRST | FLAG_PREFETCH_UNINTERRUPTIBLE`
  (spike S1's cheapest strategy), and serializes class, resource id (its
  `pkg:id/` prefix in the string table), text, content description, screen
  bounds and the node flags, visibility to the user included. Before reading
  it waits for the screen to go idle, meaning no accessibility event for
  200 ms (design D8's quiet window), for at most `idle_ms`: 500 ms when the
  request names none, no wait at all for 0. An endless animation keeps
  sending events, so the wait then lasts exactly the bound; the platform's
  own `waitForIdle` is never called. Node ids follow
  the walk. `max_depth` (levels below each root, default and ceiling 256) and
  `max_nodes` (default 10,000) bound what is serialized, not what is counted:
  past either cap the walk goes on counting, up to 100,000 nodes, so
  `node_count` is the screen's full count, the omitted count is `node_count`
  minus the nodes serialized, and `truncated` names the cap that cut (bit 0
  depth, bit 1 nodes, bit 2 a window without a root or with a child that
  could not be read, below). The visible count is the nodes whose `visible`
  flag is set. `seq` is the last tree event sent before the walk began. A
  read whose deadline passes stops at the next node or child it would fetch.
  With `--trace` the agent prints `trace snapshot id=<id> windows=<n>
  nodes=<total> visible=<n> serialized=<n> truncated=0x<bits> queued_ms=<ms>
  idle_ms=<ms> read_ms=<ms> round_trips=<n> restarts=<n>`, `queued_ms` the
  time from the request's arrival to the start of its read, the round trips
  read from the accessibility client's interaction counter, the restarts
  counting walks the tree changed under (below).
- **Children that cannot be read** (task 4.11). On a debuggable build, such
  as the emulator's `userdebug` image (`ro.debuggable=1`), `getChild` can
  throw instead of returning a child. The walk fetches children with
  `FLAG_PREFETCH_UNINTERRUPTIBLE`, for which the accessibility client waits
  for a list of nodes. When two requests for the same node wait in the app
  together, as they can while its UI thread lags (the agent's event thread
  fetches the source of each event, which can be a node the walk is
  fetching), the app answers the one it handles second with the first's
  node through the single-node callback
  (`AccessibilityInteractionController.getSatisfiedRequestInPrefetch`). If
  that one is the walk's, the client has its answer but no list, and its
  integrity check, which only debuggable builds run, calls `size()` on the
  missing list: a `NullPointerException` from
  `AccessibilityInteractionClient.checkFindAccessibilityNodeInfoResultIntegrity`.
  A release build returns no child there instead, which the walk takes for a
  child that went away. Under a parent that did not change (below), the
  agent fetches a child whose fetch throws once more after 50 ms, while the
  read has waited less than 100 ms for such retries in all (task 10.9): a
  read whose children keep throwing spends two retries and skips the rest
  without waiting, rather than waiting 50 ms for each. When the retry throws
  too, or the read's retries are spent, the child is skipped: it counts in `node_count`, so the omitted count includes
  it, but neither it nor its subtree is serialized; `truncated` gets bit 2;
  its window's `emits_events` is absent unless the walk met Compose; and a
  collection that lost it reports no items in view. The read itself does
  not fail. The first failure, with its stack trace, and the retry's
  outcome are logged at debug level under the logcat tag `mobipilot`,
  and so, once per read, is the first child skipped because the retries
  are spent.
- **A tree that changes under a walk** (task 10.9). A child that goes away
  while a walk is under way cannot be fetched either: the app answers the
  walk's uninterruptible request for a node it no longer has with a list
  holding only null, so on a debuggable build the integrity check throws a
  `NullPointerException` (from `ArrayDeque.add(null)` in
  `checkFindAccessibilityNodeInfoResultIntegrity`), and a release build
  returns no child. A tap that takes a screen away mid-walk, such as the
  Compose fixture's 500 cells, leaves hundreds of such children; at 50 ms
  and two round trips each, one walk would take seconds. So a child the
  walk cannot fetch, thrown or null, sends it to look at the parent once,
  afresh: a copy of the parent is refreshed, one round trip without
  prefetch, which bypasses the cache without filling it and meets no
  integrity check. A parent that is gone or has other children than the
  walk saw (their ids, by the hidden `getChildId`) means the tree changed:
  the walk is abandoned, the window's cached nodes are evicted, and the
  read starts again from the window roots, at most twice per read; past
  that the walk keeps what it saw and `truncated` gets bit 2. The change
  and the exception that revealed it are logged at debug level. Under a
  parent that did not change, a null child went away and is left out,
  and a thrown one is fetched again as above.
- **Window metadata** (task 3.6, `Semantics.kt`). Each window says whether
  its content sends change events: `false` when the walk met Compose content
  (a class under `androidx.compose.`, or a node advertising Compose's
  `androidx.compose.ui.semantics.id` extra data, which is all a Compose
  dialog shows), `true` when a complete walk met none, absent for a window
  without a root. It names a system owner, by package, for every window that
  is not an application's (status and navigation bars, the keyboard,
  overlays) and for application windows of the platform's own packages
  (`android`, SystemUI, the permission controllers and package installers,
  the intent resolver) or of the launcher, which the hidden
  `IPackageManager.getHomeActivities` names (7 ms, once). And it is modal
  when it floats inset from the display's edges on both axes (the display
  size from the hidden `DisplayManagerGlobal`) with no application window
  listed below it: the platform leaves out of the interactive windows every
  window a touch-modal window blocks, so on the API 36 emulator a Compose or
  React Native alert and a permission prompt are each the only application
  window, while a letterboxed activity spans the display along one axis.
- **Scroll semantics** (task 3.6). A node that is scrollable or offers a
  scroll action carries its axis (from the directional scroll actions, else
  from a collection one item wide or high), whether it can scroll back and
  forward (from `ACTION_SCROLL_BACKWARD` and `ACTION_SCROLL_FORWARD`, else
  from the directional actions), and for a collection its items along the
  axis with the items in view: from the children's collection item infos
  when every child in view has one, from the child indices when every item is
  a child (Settings lays out all 26 of its rows, only 2 with item infos), or
  at either end, where the children in view are the first or the last items.
  A Compose lazy list reports its row count but no row indices, so mid-list
  its position stays unknown; a React Native list reports its scroll actions
  and no collection. A scrollable node with a range info instead reports its
  position as a percentage of that range. The children are those the walk
  fetches anyway, so none of this costs a round trip.
- **Change events.** Accessibility events become protocol events, numbered
  per stream and per connection from 1. Content changes, text, selection,
  scroll and focus events go on the tree stream with the window id and the
  child-index path from the window root to the event's source, found by
  climbing parents in the platform cache (hidden `getSourceNodeId` and
  `getChildId`); window state changes and `TYPE_WINDOWS_CHANGED` (added,
  removed, bounds, focus, state) go on the window stream. The platform cache
  has processed each event before the agent sees it, so the named subtree is
  fresh for the next read while the rest of the window stays cached.
- **Compose windows.** A window a snapshot marks as sending no change
  events hosts Compose, which sends no events to UI automation (spike S1),
  Compose dialogs included. While a host is connected the agent re-reads
  such windows in full every `--compose-poll-ms` (default 1000, 0 turns it
  off, never more often than four times the last re-read took), after
  evicting their cached nodes (hidden `AccessibilityCache.clearSubTree` on a
  fresh root), diffs the result against the last read the host received, and
  sends a tree event naming the deepest subtree holding every difference.
  Only windows a snapshot has shown the host are re-read. Every tree read
  runs on one thread, and a re-read yields to a snapshot or resync request
  that waits for it (task 10.9): the walk checks before each node and each
  child it fetches, so the request starts within one round trip. A re-read
  that yields during its walk has evicted the windows, so the request reads
  them afresh and its answer carries their change; one that yields before
  evicting anything runs again at the next 100 ms tick. Running re-reads on
  a thread of their own instead would put two requests for one node in the
  app at once, the case that makes `getChild` throw (task 4.11). With
  `--trace` each re-read prints `trace compose windows=<ids> nodes=<n>
  read_ms=<ms> round_trips=<n> restarts=<n> changed=<window:path or ->`, or
  `trace compose yielded windows=<ids> read_ms=<ms>` when it yields.
- **Input.** `tap`, `swipe` and `key` go through the hidden
  `InputManagerGlobal.injectInputEvent(event, WAIT_FOR_RESULT)` (design D2),
  never the `UiAutomation` overloads, and each is answered with
  `{accepted}`, true only when the platform accepted every event. A tap is
  DOWN and UP with a finger at one point; with `duration_ms` it is a long
  press held that long. A swipe is a multi-step gesture: DOWN at the start,
  a MOVE every 8 ms along the line on the real clock, so the app sees the
  velocity the duration implies, and UP at the end, where the content
  flings on at that velocity. With `rest_ms` (task 10.16) the pointer rests
  at the end that long, then a MOVE one pixel on along the line and the UP
  there end the gesture: the platform's velocity tracker takes a pointer
  that has not moved for 40 ms as stopped when its next event comes, and a
  View-based list, such as React Native's scroll view, takes its velocity
  from the MOVEs before the UP, so the content stops where the pointer left
  it (Compose drops the velocity itself when the UP comes more than 40 ms
  after the last MOVE). A key is DOWN and UP
  from the virtual keyboard with the given meta state. A gesture whose
  deadline passes is cancelled with ACTION_CANCEL, never left down. Input
  runs on its own thread, so a tap never waits behind a tree read. After an
  action the idle wait counts from it, the next snapshot evicts the Compose
  windows' cache before reading them (they report nothing the action
  changed), and the Compose poll comes forward to 200 ms after the action.
  Input the agent did not inject, such as the emulator controller's, starts
  none of this: the host asks for the eviction with the snapshot's
  `evict_event_less` (task 3.7), which evicts the Compose windows' cache
  before the read as an injected action does, and leaves the tree stream and
  every other window's cache alone.
- **Text.** `text_set` targets the node the request names from the last
  snapshot, or else the node with input focus (`findFocus(FOCUS_INPUT)`),
  refreshed first. When it is editable and offers `ACTION_SET_TEXT`, the text
  is set in one action and the answer names `direct`; otherwise, or when
  `mode` asks for keys, the text is typed as key events from the virtual
  keyboard's character map, after the node gets input focus and, if it
  holds text, Ctrl+A so the keys replace it, and the answer names `keys`.
  `mode` direct on a node without the action, a character the key map
  cannot type, no focused element or a node id not in the last snapshot are
  answered with `invalid_params` naming the reason. Text counts as an
  injected action for the idle wait and the Compose re-read.
- **Screenshots.** `screenshot` captures with the public
  `UiAutomation.takeScreenshot()` only (design D2), which returns the display
  as the user sees it, upright and in landscape dimensions when the display
  is turned, scales it when `max_dimension` is below its longer side, and
  encodes JPEG (default, quality 80) or PNG. `rotation` is the display's
  `Surface.ROTATION_*`, read from the hidden `DisplayManagerGlobal`. Captures
  run on their own thread.
- **Bounds probes** (task 10.11, `Bounds.kt`). `bounds` reads the nodes it
  names, by their ids in the last snapshot, again from the app with
  `AccessibilityNodeInfo.refresh()` on a copy of each node, which bypasses
  the platform's node cache and prefetches nothing: one round trip to the
  app's UI thread per node. It answers each node still on screen with its
  bounds now, in the request's order, and leaves out a node that is gone,
  whose refresh throws, or that the last snapshot did not hold. Views an
  app moves without a change event, as a Compose list dragged by input the
  agent did not inject, keep their old bounds in the cache, and only a
  probe sees them change; the host probes a few anchor nodes while it
  waits for the screen to settle without frames. Probes run
  on their own thread, beside tree reads, so one never waits behind a
  walk. A snapshot's `evict` names windows whose cached nodes the agent
  evicts before reading, as it does for the Compose windows after an
  action, so a read after the probes found the nodes moved shows where they
  are. With `--trace` each probe prints `trace bounds id=<id> nodes=<n>
  found=<n> us=<us> round_trips=<n>`.
- **Transformed windows** (task 10.11, `Semantics.transformed`). From
  Android 14 the platform reports a window it animates in or out at one
  frame of that animation, to reads and probes alike, until the animation
  ends and the window's bounds change at once: on the API 36 emulator the
  Expo fixture's launch reads scaled to about 95% for about 300 ms over the
  launcher, and slid partly off the display for about 500 ms over another
  app, with no event and no move meanwhile. A snapshot flags such a window
  `transformed`: its frame partly off the display, or its frame or its
  root's bounds on screen at another size than the root's bounds in the
  window, the layout's size, which the platform reports from Android 14.
  The frame, not the root, is checked against the display, since a window
  panned for the keyboard moves its root and not its frame; the frame's
  size is checked as well as the root's, since a root fetched again after
  an eviction can come back unscaled while the frame and the other nodes
  still read scaled (5 of 129 reads of the app's window in 30 launches over
  the launcher). Before Android 14 only the first test applies.
- **Input-method windows** (task 10.25, `KeyboardArea.kt`). The platform
  gives a window the bounds of its touchable region
  (`AccessibilityWindowInfo.getBoundsInScreen` is the bounds of
  `getRegionInScreen`, from Android 11), and an input method can take
  touches over pieces of the screen far apart. On the API 36 emulator,
  whose touchscreen also reports a stylus source, a focused text field
  brings up Gboard's stylus toolbar, a pill at the left of the screen,
  (21, 898) to (169, 1588) pixels, and its region adds the navigation bar the input
  method draws across the bottom edge, (0, 2337) to (1080, 2400), a
  transparent strip with the gesture handle: the platform's bounds, the box
  around both, ran from 342 points down across the screen over content the
  input method leaves in view, and the mirror counted all of it as hidden.
  From Android 11 a snapshot gives an input-method window the box around
  the pieces of its region (read with the window, no round trip) that hold
  one of its nodes visible to the user, lying within the piece: the pill
  for the toolbar, and for Gboard's emoji panel beside it, (186, 730) to
  (1080, 1755), the box around both, though its input area node spans the
  window and holds no piece. A docked keyboard's region is one piece, the
  keys and the navigation bar below them, which it keeps whole although no
  node of its own lies in that bar: (0, 1517) to (1080, 2400) for the
  keyboard Gboard shows for a password field. When no piece
  holds a node, and before Android 11, the window keeps the platform's
  bounds.
- **Nodes drawn over their siblings** (task 10.28, `Stacking.kt`). A view
  group gives its children to accessibility sorted by where they lie, top
  to bottom and then left to right, not in the order it draws them, and the
  platform reports no occlusion inside a window: `isVisibleToUser` stays
  true for a node a sibling is drawn over. On the API 36 emulator
  Bluesky's recent searches and typeahead are an `AbsListView` drawn over
  the Explore page, both at (0, 406) to (1080, 2400) pixels, and the tree
  lists the overlay first. The order a parent draws its children in is a
  node field of its own (`getDrawingOrder`, from Android 7; 3 for the
  overlay, 2 for the page), so a snapshot flags `on_top` each child the
  user can see, with an area, that overlaps a sibling the user can see and
  is drawn after every such sibling (read with the node, no round trip);
  the mirror cuts what such a node covers. A child drawn over some of the
  siblings it overlaps and under another is not flagged, and siblings
  drawn at the same place in the order, as views not yet laid out are,
  cover neither.
- **Resync.** `resync` answers the last sequence number sent on the stream,
  read and written under the lock events take; for the tree stream the node
  cache is emptied first, so the host's next snapshot is a full read.
- **Liveness.** The agent pings a host it has not heard from for a second and
  closes the connection after three seconds of silence, as the protocol
  crate's sessions do.
- **Reuse.** The agent outlives a connection: a later connection gets a fresh
  hello with the same token, and a new connection replaces the current one,
  so a restarted daemon reuses the running agent.
- **Stop.** `shutdown` is answered with `{}` after a `shutting_down`
  lifecycle event; the agent releases UI automation (which also restores the
  rotation state the connection recorded) and exits with status 0, leaving
  no process. The agent outlives the `adb shell` that started it (it is
  reparented to init when that shell goes), so a host that leaves without
  `shutdown` is covered by the idle exit: after `--idle-exit-ms` (default
  30,000; 0 never) without a connected host, counted from start and from each
  disconnect, it releases the role and exits. A connected host keeps it
  however quiet. SIGTERM ends it without shutdown hooks (ART runs none for
  it), and the platform releases the role on the process's death, as it does
  for SIGKILL. App restarts and rotation need nothing of the agent: window
  events announce them and the next read follows.
- **Test hooks** (`TestHooks.kt`). `--test-hooks` arms faults for the host
  tests from the environment; without the flag the environment arms nothing.
  `MOBIPILOT_TEST_GET_CHILD_NPE=<times>:<resource id>` makes `getChild`
  in a tree read throw, in place of the child with that resource id and
  `<times>` times in all, the `NullPointerException` that the accessibility
  client's integrity check throws on a debuggable build; a resource id ending
  in `*`, such as `cell-*`, names every child whose resource id starts with
  what precedes it. The exception has the platform's message and top frames,
  and each throw prints `test-hook get_child_npe id=<resource id>
  index=<child index> left=<n>`.
  `MOBIPILOT_TEST_PAUSE_AT_CHILD=<nth>:<ms>:<resource id>` makes the walk
  wait `<ms>` ms before it takes the child with that resource id, the
  `<nth>` time `getChild` returns it, or until the read is abandoned, so a
  test can change the screen under a walk; it prints `test-hook pause
  id=<resource id> index=<child index> ms=<ms>` as the wait starts and
  `test-hook resume id=<resource id> waited_ms=<n> abandoned=<true|false>`
  as it ends. `MOBIPILOT_TEST_GET_CHILD_AS_RELEASE=1` makes `getChild`
  return null where the platform's call throws, as a release build does.
  A malformed value is a usage error (exit 2).

## Dex size

| Measure | Shrunk (R8, shipped) | Unshrunk (`SHRINK=0`, d8) |
| --- | --- | --- |
| `classes.dex` | 137,972 bytes | 2,447,280 bytes |
| `mobipilot-android.jar` (deflated) | 70,708 bytes | 734,022 bytes |
| Dex contents | 167 classes, 813 method references | 1,237 classes, 13,434 method references |
| Toolchain | Kotlin 2.4.20, R8 and D8 from build-tools 37.0.0, `--release --min-api 26` | the same |

`test.sh` fails when `classes.dex` is not under 300,000 bytes (task 4.10).
Unshrunk, the Kotlin stdlib accounts for almost all of the size: the
banner-only agent of task 1.5 dexed to 2,281,104 bytes with build-tools
36.0.0. The build is reproducible: repeated builds produce byte-identical dex
files. Sizes depend on the toolchain, so compare builds made with the same
Kotlin and R8 versions.

## Smoke test

```sh
./build.sh && ./test.sh                  # the only connected device
ANDROID_SERIAL=emulator-5554 ./test.sh   # a chosen device
```

`test.sh` checks that the jar's only member is `classes.dex` and pushes the jar
to `/data/local/tmp`. It then runs the agent through `app_process` three times:
with `--version`, with no arguments, and with an unknown argument. Each run has
a 30-second timeout on the device. The test checks:

- the version in the banner is the content of `VERSION`, checked on its own
  first, so that a jar built from another `VERSION` fails naming both; the
  script names no version itself;
- the banner equals `mobipilot-android <VERSION> protocol=<n>` exactly,
  where `<n>` is read from the codec's `Protocol.VERSION`;
- the exit statuses are 0, 0 and 2;
- the unknown argument produces `unknown argument` on stderr;
- `serve` without a socket name prints a usage line and exits 2;
- no process with `dev.mobipilot.agent.Main` in its command line is left
  running.

It removes the pushed jar on exit and stops at the first mismatch with a
non-zero status and a `FAIL:` message.

## Host tests

`host-tests/` is a Cargo package outside the repository workspace (its
manifest declares its own `[workspace]`) that depends on `crates/protocol` by
path. Its tests start the agent the way the daemon will, open its socket as an
adb server service stream and drive `protocol::session::HostSession`:

```sh
./build.sh
cd host-tests
MOBIPILOT_ANDROID_SERIAL=emulator-5554 cargo test -- --nocapture
cargo test                       # without a device: every test prints why it skips
cargo clippy --all-targets -- -D warnings && cargo fmt --check
```

`tests/measure.rs` holds measurements rather than checks, ignored by default:

```sh
MOBIPILOT_ANDROID_SERIAL=emulator-5554 cargo test --test measure -- --ignored --nocapture --test-threads 1
```

It times ten attaches (spawn to ready line, handshake, first snapshot), ten
cold and twenty warm reads of the Compose and Expo 500-cell screens (a tree
resync empties the cache before each cold one), 200 taps, twenty direct and
five typed 40-character texts, and (`measure_bounds_probes`, task 10.11)
bounds probes of 1, 2, 4 and 8 nodes on the Expo Login and Compose Big
screens. On the API 36 emulator, shared with other work (host load 5 to 8):

| Measure | p50 | p95 |
|---|---|---|
| Spawn to ready line (ownership, active window, listening) | 208 ms | 229 ms |
| Connect and handshake over an adb service stream | 3.3 ms | 3.7 ms |
| Compose Big, cold read in the agent (464 round trips) | 353 ms | 459 ms |
| Compose Big, warm read in the agent (2 round trips) / host round trip | 3 ms / 8.4 ms | 3 ms / 9.0 ms |
| Expo Big, cold read in the agent (505 round trips) | 442 ms | 889 ms |
| Expo Big, warm read in the agent (2 round trips) / host round trip | 4 ms / 11.3 ms | 5 ms / 12.7 ms |
| Tap acknowledgement, host round trip (0 of 200 over 50 ms) | 3.6 ms | 4.5 ms |
| 40 characters set directly, host round trip | 11.4 ms | 27.7 ms |
| 40 characters typed as keys, host round trip | 813 ms | 971 ms |

The tests run one at a time, since they share the device and its single UI
automation role. Each one starts its own agent from a jar pushed under a
unique name, and kills it by pid (after checking that `/proc/<pid>/cmdline`
still names its socket) and removes the jar when it ends. They need the
Compose and Expo fixtures installed (`fixtures/`) and put back every device
setting they change. Every fixture launch first puts the display back in
touch mode, which the tests that inject key events take it out of: an app
launched out of touch mode gives its first field focus, and the keyboard is
up before a test taps anything.

## Spec scenarios and their checks

Every agent-side scenario of `specs/android-driver/spec.md`, and the
agent-side behaviour of `specs/device-protocol/spec.md`, maps to a named
check. Rust tests are `host-tests/tests/<file>.rs::<name>`; `test.sh` names
its checks in its `ok:` lines. Two requirements of the android-driver spec
have no agent side and are not listed: *Target discovery*, which is the
host's adb client, and *Emulator fast path*, which is the host's gRPC client
(both in `crates/android`). *Request multiplexing* is the protocol crate's;
the agent answers by id and its tests exercise it throughout.

| Requirement | Scenario | Checks |
|---|---|---|
| device-protocol: Version negotiation on connect | Common version selected | `handshake::the_agent_speaks_first_with_a_hello_naming_protocol_1_and_its_token` |
| | No common version | `handshake::a_host_speaking_only_a_newer_version_is_refused_and_the_agent_exits_for_replacement` |
| device-protocol: Capability advertisement | Command needs an unadvertised capability | `handshake::the_hello_advertises_every_capability_this_build_implements` |
| device-protocol: Structured errors | Transient versus permanent failure (unknown method) | `handshake::an_unknown_method_gets_a_permanent_error_and_the_connection_stays_usable` |
| device-protocol: Liveness detection | Agent side of the pings | `handshake::the_agent_pings_a_silent_host_every_second`, `handshake::every_ping_answer_keeps_a_quiet_session_open_past_the_peer_timeout`, `handshake::the_agent_closes_a_connection_whose_host_stops_answering` |
| design D3: token and peer check | | `handshake::a_host_expecting_another_token_refuses_the_hello_and_the_agent_keeps_serving`, `handshake::a_peer_that_is_not_the_shell_user_gets_no_hello` |
| android-driver: Agent deployment without installation | First attach | `lifecycle::a_first_attach_serves_a_snapshot_without_installing_a_package` |
| | Compatible agent reused | `handshake::a_later_connection_reuses_the_running_agent` |
| | Incompatible agent replaced | `handshake::a_host_speaking_only_a_newer_version_is_refused_and_the_agent_exits_for_replacement` |
| android-driver: Single ownership of UI automation | Another tool holds automation | `ownership::an_attach_while_uiautomator_events_holds_the_role_fails_naming_it`, `ownership::a_second_agent_names_the_first_as_the_holder` |
| | Force option | `ownership::force_takes_the_role_over_from_uiautomator_events` |
| | Role held with interactive windows | `ownership::the_agent_holds_ui_automation_with_interactive_windows_once_ready`, `ownership::shutdown_releases_the_role_for_the_next_owner` |
| android-driver: Tree acquisition across windows | Keyboard is included | `tree::the_keyboard_window_appears_with_its_keys_when_a_field_is_focused` |
| | Node limit reached | `tree::a_lower_node_cap_truncates_and_still_reports_the_full_count`, `tree::a_lower_depth_cap_truncates_below_it_and_still_reports_the_full_count` |
| | Attributes of every node, 500-node screens | `tree::the_compose_500_cell_screen_returns_every_cell_with_total_and_visible_counts`, `tree::the_expo_500_cell_screen_returns_every_cell_with_total_and_visible_counts` |
| | A child the platform fails to return (task 4.11) | `getchild::a_compose_child_whose_fetch_throws_once_is_fetched_again_and_the_read_is_complete`, `getchild::an_expo_child_whose_fetch_throws_once_is_fetched_again_and_the_read_is_complete`, `getchild::a_compose_child_whose_fetch_throws_twice_is_skipped_and_counted_as_omitted_in_a_truncated_read`, `getchild::an_expo_child_whose_fetch_throws_twice_is_skipped_and_counted_as_omitted_in_a_truncated_read` |
| | Children that keep throwing (task 10.9) | `teardown::a_read_whose_every_cell_throws_retries_within_its_budget_and_skips_the_rest` |
| | A subtree torn down during a read (task 10.9) | `teardown::a_snapshot_whose_walk_meets_a_torn_down_subtree_reads_the_new_screen_from_the_root`, `teardown::a_snapshot_whose_walk_meets_a_torn_down_subtree_as_a_release_build_reads_the_new_screen` |
| android-driver: Bounded idle waiting | Continuous animation | `idle::a_snapshot_during_an_endless_animation_returns_within_the_default_bound_plus_read_time` |
| | No wait at all, a requested bound, a quiet screen | `idle::idle_zero_reads_at_once_during_an_animation`, `idle::a_requested_bound_caps_the_wait`, `idle::a_quiet_screen_is_read_without_waiting_for_the_bound` |
| android-driver: Change events | Single field changes | `events::editing_one_react_native_field_emits_events_naming_that_field_only` |
| | Window changes, sequence numbers | `events::a_keyboard_appearing_is_reported_on_the_window_stream` (and the numbering check in every events test) |
| | Compose windows re-read on a poll (design D5) | `events::a_compose_window_is_reread_on_a_poll_and_its_change_reported` |
| | A Compose re-read that meets a torn-down subtree (task 10.9) | `teardown::a_compose_reread_that_meets_a_torn_down_subtree_reads_the_new_screen_and_reports_the_change` |
| device-protocol: Event channel with sequence numbers | Agent side of a resync | `events::a_tree_resync_answers_the_last_sequence_and_the_next_read_is_full` |
| android-driver: Input injection | Tap acknowledged | `input::a_tap_is_acknowledged_as_accepted_within_50_ms`, `input::a_tap_the_platform_refuses_is_acknowledged_as_not_accepted` |
| | Long press, swipe with duration, multi-step gesture, keys | `input::a_long_press_holds_for_its_duration`, `input::a_swipe_with_duration_scrolls_the_list`, `input::a_slow_multi_step_drag_moves_the_list_along_its_path`, `input::key_presses_are_acknowledged_and_typed_into_the_focused_field` |
| | A swipe that rests before the pointer lifts (task 10.16) | `input::a_swipe_that_rests_before_the_lift_moves_the_list_as_far_as_the_pointer` |
| | Compose windows read fresh after an injected action (design D5) | `input::a_tap_on_a_compose_tab_is_in_the_next_snapshot_without_a_poll` |
| | Compose windows read fresh after input the agent did not inject (task 3.7) | `events::a_snapshot_evicting_event_less_windows_sees_input_the_agent_did_not_inject` |
| Bounds probes and eviction by window (task 10.11) | Nodes that moved without a change event | `bounds::a_probe_answers_the_nodes_of_the_last_snapshot_with_their_bounds`, `bounds::a_probe_sees_rows_a_drag_moved_that_the_last_snapshot_does_not_have`, `bounds::a_snapshot_evicting_a_window_reads_it_again_in_full`, `handshake::the_hello_advertises_every_capability_this_build_implements` |
| | Windows the platform animates in (task 10.11) | `bounds::a_window_the_platform_scales_in_reads_as_transformed_until_it_comes_to_rest`, `bounds::a_window_the_platform_slides_in_reads_as_transformed_until_it_comes_to_rest` |
| Input-method windows (task 10.25) | A floating toolbar, an emoji panel beside it, a docked keyboard | `codec-test.sh`: the checks of `unit-test/KeyboardAreaTest.kt` |
| Nodes drawn over their siblings (task 10.28) | Bluesky's search overlay over the Explore page, a drawer's hidden backdrop, Compose's orders | `codec-test.sh`: the checks of `unit-test/StackingTest.kt` |
| Platform reads by level (task 10.3) | Android 8.1's windows changes, scroll actions and node cache, beside API 36's | `codec-test.sh`: the checks of `unit-test/LevelsTest.kt` |
| android-driver: Direct text setting with fallback | React Native text input | `text::a_focused_react_native_input_is_filled_directly_in_one_operation` |
| | Element rejects direct setting | `text::a_focused_element_without_direct_setting_gets_key_events_and_the_fallback_is_named` |
| | Keys on request, a named node, refusals | `text::keys_on_request_replace_the_field_text_and_name_the_key_method`, `text::a_node_named_from_the_last_snapshot_is_set_directly`, `text::direct_text_for_a_node_without_it_or_an_unknown_node_is_refused` |
| android-driver: Screenshot capture | Landscape screenshot | `screenshot::a_landscape_screenshot_has_landscape_dimensions_and_the_display_orientation` |
| | Portrait, default format, scaling | `screenshot::a_portrait_screenshot_is_a_jpeg_of_the_display_and_scales_on_request` |
| device-protocol: Framed self-describing messages | Oversized frame is rejected explicitly (agent side) | `tree::a_snapshot_over_the_negotiated_frame_size_is_refused_naming_the_limit_and_request` |
| device-protocol: Deadlines and cancellation | Snapshot exceeds its deadline | `tree::a_snapshot_past_its_deadline_gets_a_deadline_error_and_the_next_request_is_served` |
| | A snapshot asked for during a Compose re-read (task 10.9) | `teardown::a_snapshot_asked_for_during_a_compose_reread_is_answered_without_waiting_for_it` |
| ui-mirror: Windows without change events (agent side, task 3.6) | Compose windows marked, dialogs included | `metadata::a_compose_list_reports_its_item_range_and_rows_in_view_in_a_window_without_change_events`, `metadata::an_in_app_alert_is_a_modal_window_of_the_app_that_sends_no_change_events`, `metadata::an_expo_list_is_a_vertical_scroll_view_in_a_window_that_sends_change_events` |
| ui-mirror: Snapshot content (agent side, task 3.6) | Scroll semantics for rows out of view | `metadata::a_compose_list_reports_its_item_range_and_rows_in_view_in_a_window_without_change_events`, `metadata::an_expo_list_is_a_vertical_scroll_view_in_a_window_that_sends_change_events` |
| Window owner and modal flag (task 3.6) | Permission prompt, in-app alert | `metadata::a_permission_prompt_is_a_modal_window_owned_by_the_permission_controller`, `metadata::an_in_app_alert_is_a_modal_window_of_the_app_that_sends_no_change_events` |
| android-driver: Agent lifecycle | Daemon shutdown | `lifecycle::after_shutdown_no_agent_process_remains_and_the_role_is_free`, `handshake::shutdown_is_answered_before_the_agent_exits` |
| | No process left after the host disconnects | `lifecycle::after_the_host_disconnects_the_agent_exits_within_its_idle_bound`, `lifecycle::an_agent_no_host_ever_reaches_exits_within_its_idle_bound` |
| | App restarted | `lifecycle::the_same_agent_serves_snapshots_after_the_app_is_force_stopped_and_relaunched` |
| | Rotation | `lifecycle::the_same_agent_serves_snapshots_across_a_rotation` |
| Test hooks armed only with `--test-hooks` (task 4.11) | | `getchild::the_hook_variable_arms_nothing_without_the_test_hooks_flag` |
| Banner and arguments, the shrunk dex | | `test.sh`: `--version` and no arguments print the banner with the version in `VERSION` (task 4.12), an unknown argument and `serve` without a socket name exit 2, `classes.dex` is under 300 KB, no agent process remains |
