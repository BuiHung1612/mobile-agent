# Roadmap

Ideas taken from a survey of similar projects (agent-device, mobile-mcp, Maestro, maestro-runner, appium-mcp, droidrun, mobile-use, Open-AutoGLM, AndroidWorld/MobileWorld/Android-Lab, Midscene). Source numbers are vendor-reported and unverified. Groups are worked in order; tick items off as they land.

## A. Reliability (first)

- [ ] A1 `dispatched: no|unknown|yes` on every error, plus pre-dispatch refusals `target_covered` and `target_still_moving`. Lets an agent retry safely. (agent-device)
- [ ] A2 Distinct error code for a failed `type`/`fill` read-back, carrying the actual field value and a retry hint. Silent text-input failure was the largest execution failure in mobile-use's analysis. (mobile-use)
- [ ] A3 Stabilize the target's bounds across consecutive polls before a tap. (maestro-runner)
- [ ] A4 No-progress warning: same action on the same ref twice with an unchanged snapshot hash. (mobile-use)
- [ ] A5 `secure_surface` / `needs_human` warning on `FLAG_SECURE` or a black frame, beside the modal and keyboard warnings. (Open-AutoGLM)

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
