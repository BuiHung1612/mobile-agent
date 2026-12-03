# Tasks

- [x] 1. Tests first: `crates/cli/tests/link.rs` on the fake targets (Android no alert, iOS auto-confirm, `--no-confirm`, second link without alert, `no_handler`, invalid URL, batch), the wire line in `lines.json`; red commit.
- [x] 2. `wire`: `Link`, `reply::Link`, `no_handler`; `cli`: `link` command, output; `mcp`: the tool.
- [x] 3. Daemon: `AppControl::open_url`, the handler, the alert pick (unit-tested), the fakes' `fixture://<tab>` handler and `Open in` alert; Android and Simulator drivers.
- [x] 4. README, `help agent`, CHANGELOG; run on the Simulator and an Android device and record timings in the commit.
