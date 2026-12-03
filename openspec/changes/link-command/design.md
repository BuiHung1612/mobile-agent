# Design

## D1. One daemon action, `link`
A wire action beside `open`, run on the target's worker like every target command, so the claim, `--force`, sessions and `target_claimed` behave as `open`'s. Its reply carries the interactive listing's data (the session's refs are remembered as after `snapshot -i`) with `linked`, `app`, `confirmed`, `settled`, `elapsedMs` and, when one stands in front, `alert`.

## D2. Delivery per driver
`AppControl::open_url(url, app, deadline)`, default `unsupported`. Simulator: the driver's `Lifecycle::open_url`, a call of `-[SimDevice openURL:error:]` in the daemon's process, the baseline `simctl openurl` being a spawn of a process that makes the same call. Android: `am start` with an argv-built command line, each argument single-quoted for adbd's shell. Physical iPhones: not supported (`unsupported`).

## D3. The `Open in` alert
After the delivery the handler waits as `open` does, the first effect then the settle. A system dialog in front is a candidate only when the target is iOS and its buttons say what it is without a language: a button whose name is a known Cancel word beside one other, or a button named with a known Open word. The confirm button is the one not Cancel; the words are a fallback list (`Open`, `Mở`, `Ouvrir`, `Öffnen`, `Abrir`, `Apri`, `開く`, `打开`, `열기`; `Cancel`, `Hủy`, ...), never a match on the alert's title, which carries the app's name. A dialog that is neither (a permission alert) is left in front and named in `alert`, as `open` does. After the tap the screen settles again.

## D4. `no_handler`
A driver that says so (Android's `unable to resolve Intent`, CoreSimulator's `-10814`) fails at once. Otherwise, when the settle saw no tree or frame change, no alert came and the app in front is the one before, the link failed silently, which is how an iOS Simulator treats some schemes: `no_handler`, the message saying a link to the screen already shown looks the same.

## D5. Claim
The app in front after the link, unless it is system UI, becomes the session's app (`--app` first), so `close` stops it as after `open`.
