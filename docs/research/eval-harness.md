# Eval harness (roadmap C2): a design

Status: design plus a 3-task runner on the fake driver (`crates/bench/tests/tasks.rs`). Nothing here ran on a real device; claims about emulators and Simulators are marked unverified. Ideas from AndroidWorld, MobileWorld and Android-Lab: each task has programmatic init, a programmatic success check and teardown; a step budget; no LLM judge. Their numbers are vendor-reported and not checked here.

## What exists

- `crates/bench` (`mobipilot-bench`, ~18k lines with tests): a latency benchmark, not a task eval. Reusable parts: `FakeDevices` (tests/common: private socket dir, a daemon serving `MOBIPILOT_FAKE_TARGETS`, env isolation, shutdown on drop), `process::run` (deadline, captured output, ETXTBSY retry), `CliAdapter` (drives `mobipilot --json` against a target, with `get text`/`get value` read-backs), `flow.rs` (steps once, golden `EndState` of texts/present/counts per fixture), the `report`/`markdown` writers, `trend` (previous run vs this run). Not reusable as is: `FakeAdapter` in bench is a scripted timing source with no app state; flows end in `AssertText` on the same screen the agent sees, so they cannot catch an action that showed a result without changing app data.
- `fixtures/` (SwiftUI, Expo, Compose): one contract (`fixtures/CONTRACT.md`): ids `login-*`, `row-1..200`, `detail-n`, `cell-1..500`, `anim-toggle`, `system-*`; deterministic, no network. They keep all state in memory (UI state lifted to the root). I found no database, preferences or file writes in their READMEs, so there is nothing for sqlite or `adb shell content` to read in them today.
- Fake driver (`crates/daemon/src/fake/`): an in-process fake device that implements the fixture app with state (login status, list detail, tabs, keyboard, typing modes), a settings app and a placeholder app. The CLI and daemon tests and the bench's own tests already run on it (`android:emulator-5554`, `ios:FAKE-IOS-1`). It is the CI state source.
- `mobipilot batch 'cmd' 'cmd'` (or argv arrays on stdin/`--file`, `--bail`, per-step `expect`): runs steps in order and returns one array of `{command, success, result, error, code?, warning?}` plus the final delta. That array is the step log.

## A task

A task is a directory (or one JSON entry): `init` (shell/adb lines or "relaunch app"), `batch` (steps as argv arrays), `checks` (state reads with an expected value), `budget` (max steps), optional `teardown`. No agent in the loop for the regression suite: the batch is the scripted "perfect agent", so a failure means the tool broke an action it claims is verified. An LLM-driven mode reuses the same init/check/budget with the model choosing steps; it is out of scope here.

```json
{"name":"login","app":"dev.mobipilot.fixture.expo","init":["relaunch"],
 "batch":[["fill","id=login-username","agent"],["fill","id=login-password","hunter2"],["click","id=login-submit"]],
 "checks":[{"read":"get text id=login-status","eq":"Welcome, agent"}],"budget":3}
```

A task passes only if every check reads its value; the batch's own `success` flags are data for the metrics, not the verdict (a verified `accepted=true` is exactly what AGENTS.md says is not proof).

## Where checks read state

| Platform | Check source (all usable today) | Limits |
|---|---|---|
| Fake driver (CI) | `mobipilot get text/value id=...` and `snapshot` through the daemon, on the fake app's state | Proves the CLI/daemon/selector/verify path, not a real app. |
| Android emulator | the same `get`, plus `adb shell`: `settings get`, `content query --uri content://...`, `dumpsys`, `run-as <pkg> sqlite3 db "select ..."` for a debuggable app, `pm list`/`pm path` | `run-as` needs a debuggable build; `sqlite3` binary availability on the image is unverified; `content query` only for providers that are exported. |
| iOS Simulator | `get`, plus files in the app container (`xcrun simctl get_app_container <udid> <bundle> data`) read with host `sqlite3` | Host-side, works on the Simulator only, unverified here. No physical-iPhone equivalent. |

Rule: prefer a read that bypasses the accessibility tree (adb/sqlite/container file), otherwise a check can pass on a tree that is wrong. `get` is the fallback and the only option on the fake driver and iPhones.

Gap: the fixtures have no persisted state. Offline apps with real data that exist on every emulator image (Settings provider, and Contacts/Calendar/Clock where the image ships them, unverified) cover Android; for deterministic data checks a small `FixtureNotes` screen (add/delete notes into SQLite or a preferences file) is cheaper than relying on system apps and would be added to all three fixtures and `CONTRACT.md`. That is a product decision, not part of this change.

## Example tasks (existing fixtures unless marked)

1. login: fill both fields, tap submit; `get text id=login-status` = `Welcome, agent`. (implemented)
2. login-bad-password: wrong password; status = `Invalid credentials`. (implemented)
3. list-detail: tab-list, tap `row-1`; `detail-1` = `Detail 1`. (implemented)
4. list-deep: `scroll --until id=row-200`, tap it; `detail-200` = `Detail 200`; budget 3 (catches scroll under/over-shoot).
5. state-survives-tab-switch: type `abc` in username, go List and back; `get value id=login-username` = `abc` (CONTRACT persistence rule).
6. big-grid: tab-big; `cell-500` present and `big-count` = `500 elements`.
7. anim-toggle: tab-anim, click `anim-toggle`; its state is off (`get` of the switch state) and the spinner frame stream settles (`wait --settle` returns without timeout).
8. in-app alert: tab-system, `system-alert`, click `inapp-alert-ok`; the alert is gone (`wait --selector id=inapp-alert-ok --state hidden`).
9. permission (Android emulator): reset with `pm revoke`, click `system-permission`, `alert accept`; check `adb shell dumpsys package <pkg>` shows the permission `granted=true` and `system-permission-status` = `Permission: granted`. Needs a real emulator; not a CI task.
10. notes-add (needs the proposed notes screen): add `buy milk`; `sqlite3 ... "select count(*) from notes where title='buy milk'"` = 1; teardown clears the table.

Negative controls matter as much: task `neg` in the runner asserts a check that does not hold fails the task, so the runner cannot pass vacuously.

## Metrics

Per task: `passed`, `steps_run`, `steps_failed`, wall time. Per suite: success rate (passed/total); wasted-step ratio = failed or no-effect steps / steps run (the repo's A4 no-progress warning marks no-effect clicks; counting those needs the warning in the batch result, which I did not verify is exposed per step); budget overrun count; `dispatched` counts of failed inputs (A1) to separate "refused, safe to retry" from "lost". Report as JSON, one row per task, compared with a committed baseline like `reports/micro/baseline.json`: any task that passed before and fails now, or a wasted-step ratio increase, fails CI. Latency is not a metric here; `crates/bench` already owns it.

## Running it

- CI: the fake driver, no device, no toolchain: `FakeDevices::new("android:emulator-5554")`, one daemon per suite, one session per task (`--session <task>`), a clean `open --relaunch` as init. Deterministic by construction, so any failure is a regression. This is what `crates/bench/tests/tasks.rs` does; the test took 13 to 27 s for 2 tests on this host in a debug build (most of it daemon and settle time; not profiled).
- Local emulator: the same runner with `--device <serial>` and an `init` that is `adb shell pm clear <pkg>` plus `am start`; checks may use the adb/sqlite column. Needs a prebuilt fixture APK (`fixtures/*/build.sh`). One agent per device (AGENTS.md); use a private `MOBIPILOT_SOCKET_DIR`.
- Simulator: same, with `simctl` init and container reads. Unverified.

## Reusing crates/bench

Smallest path, already taken: keep the runner inside the bench crate's tests so it reuses `FakeDevices` and the built `mobipilot`. To turn it into a command (`mobipilot-bench tasks <dir>`):

1. Move `FakeDevices` env handling out of `tests/common` into the library (about 60 lines), so the binary can start a fake daemon for `--fake`.
2. Load tasks from JSON (the shape above), replacing the Rust `const` list; use `process::run` for the deadline instead of `Command::output`.
3. Add an `init`/`check` executor that accepts `adb shell ...` and `sqlite3 ...` lines with a per-task timeout; refuse a check source on a platform that lacks it.
4. Emit rows through `report`/`trend` so a nightly run is compared with the previous one; add a `tasks` section to the benchmark-harness spec.

Roughly 300 to 500 lines, and the fixtures' notes screen is the larger item. Not built: an LLM-driven mode, task generation, parallel devices, and a result schema shared with the latency report.

## Honest limits of the runner as built

It runs a scripted batch, so it measures the tool, not an agent. The fake app is the project's own model of the fixtures, so a bug shared by the fake and the daemon would pass. Check sources for real devices are described, not exercised.
