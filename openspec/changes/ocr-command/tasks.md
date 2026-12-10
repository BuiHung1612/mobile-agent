# Tasks

- [x] 1. `wire`: `Ocr`, `reply::Ocr`, the schema and line tests; `cli`: the `ocr` command, help and output; `mcp`: the tool in the read-only profile.
- [x] 2. Daemon: `ocr.rs` (Vision through `objc2`, `to_points`, `region_fractions`, `within`), the handler beside `screenshot`, `ocr_unavailable` and `ocr_failed`; unit tests of the conversion, a Vision read of a fixture image whole and by region, and the typed failure on the fake target.
- [x] 3. `AGENTS.md` OCR section, the command's help, `crates/daemon/README.md` codes, CHANGELOG.
- [x] 4. Busy CoreDevice captures retried up to 4 times; CoreDevice errors as description, code and domain; the CLI read timeout counting `defaultTimeout` with a clearer 30 s message; tests on the fake device and a silent socket.
- [x] 5. Run on an iPhone SE (iOS 18.5): `ocr` then `tap --points` of a label's center; numbers under Measured.
- [ ] 6. A nicer error when Vision itself fails: today the user sees `ocr failed: ... CRImageReaderError error 1` or `e5rtError`, which `AGENTS.md` explains.
- [ ] 7. A daemon-side cutoff so a command is skipped when its client gave up during a slow first attach: needs new worker state, and the CLI's `MOBIPILOT_DEFAULT_TIMEOUT` covers it meanwhile.
- [ ] 8. Verify `ocr` on Android and on a non-macOS host: no Android device was used, and `ocr_unavailable` is compiled only off macOS and never ran.
- [ ] 9. A runtime fallback of `press home` to the runner when `dtuhidd`'s home has no effect: more than a few lines, and `MOBIPILOT_IOS_INPUT=runner` is the workaround.
