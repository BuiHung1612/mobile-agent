# Roadmap

Ideas taken from a survey of similar projects (agent-device, mobile-mcp, Maestro, maestro-runner, appium-mcp, droidrun, mobile-use, Open-AutoGLM, AndroidWorld/MobileWorld/Android-Lab, Midscene). Source numbers are vendor-reported and unverified. Groups are worked in order; tick items off as they land.

## A. Reliability (first)

- [x] A1 `dispatched: no|unknown|yes` on every failed input command (`element_covered` already refused before a tap). Lets an agent retry safely. (agent-device)
- [x] A2 Failed `type`/`fill` read-back carries the actual field value. Already true for `fill` (`text_mismatch`) and `type` (`verified:false` plus a warning); `type --verify-each` now carries it too. Silent text-input failure was the largest execution failure in mobile-use's analysis. (mobile-use)
- [x] A3 Stabilize the target's bounds across consecutive polls before a tap, refusing with `target_still_moving` (nothing dispatched) if they keep changing. (maestro-runner, agent-device)
- [x] A4 No-progress warning, for a click repeated on the same target with no frame or tree change after it (the other input commands carry no screen-changed signal yet). (mobile-use)
- [x] A5 (partial: only a uniformly black emulator frame; `FLAG_SECURE` and iOS expose no signal) `secure_surface` / `needs_human` warning on `FLAG_SECURE` or a black frame, beside the modal and keyboard warnings. (Open-AutoGLM)

## B. Tokens and latency

- [ ] B1 Tiered element lookup: cheap native query first, full tree only on a miss. Measure latency first. (maestro-runner)
- [ ] B2 Tree normalization: drop off-screen nodes; resolve a non-tappable match to its nearest tappable ancestor. (maestro-runner)
- [ ] B3 Regex selectors (`label~=`), snapshot `--depth`/`--scope`, large dumps written to a file with only path and size returned. (agent-device, appium-mcp)
- [ ] B4 State the agent-death policy: restart the agent, re-send reads only, never replay actions. (maestro-runner)

## C. Larger features (need a product decision)

- [ ] C1 Record a verified session and export it as a replayable script, optionally Maestro YAML, with secrets as placeholders. (agent-device, Maestro, Mobilewright)
- [ ] C2 Eval harness on offline, login-free apps with deterministic state checks (ADB, sqlite), no LLM judge. (AndroidWorld, Android-Lab)
- [ ] C3 Machine-readable `capabilities` and a stronger `doctor`. (agent-device)

## D. Many agents on one host

- [ ] D1 Default session scoped to the git worktree, `device release --stale`, `open --wait`. (agent-device)
- [ ] D2 Shared work queue over per-device sessions, dynamic ports, in-use detection, self-cleaning Simulator creation. (maestro-runner)
- [ ] D3 Simulator determinism: Reduce Motion on, AutoFill off. (maestro-runner)

## E. Later, low priority

- [ ] E1 Session `note` command; per-app guidance cards; HTML/JSON report from `--trace`; RRR/ROR step-efficiency metrics.
- [ ] E2 Clipboard, GPS and crash-log tools (mobile-mcp).
- [ ] E3 `skills get` so an agent loads instructions matching the installed version.

## Avoid

- Telemetry on by default.
- Depending on closed-source device agents.
