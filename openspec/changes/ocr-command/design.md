# Design

## D1. One daemon action, `ocr`, run on the target's worker
A wire action beside `screenshot`, sharing its capture helper (`shoot`: the driver's own screenshot, else the mirror's latest frame). Its reply carries `items` (`text`, `confidence`, `x`, `y`, `width`, `height`, `center`), the screen's `points`, the `level`, and `captureMs` and `recognizeMs`.

## D2. Opt-in
A tree read is 10 to 50 ms; recognition is 100 ms to seconds, and the screenshot comes first. So it is a command of its own, in no default path, and the agent decides when the tree is not enough. mobipilot is a tool, not a harness: no caching, no fallback.

## D3. Default `accurate`
`fast` missed about 40% of the lines on a dense 2000 px desktop image (66 of 113, and none from a 1000 px image) and 2 of 24 items on the iPhone SE home screen. A missed line is a missed tap target, so `accurate` is the default and `fast` is for large text.

## D4. Image captured at a 2000 px long edge
More detail than `screenshot`'s 1000 px default, for small text, at JPEG quality 90.

## D5. Points, not pixels
Vision answers boxes as fractions of the image from its bottom left. The screenshot is the screen scaled by one factor, so the same fractions of the screen's size in points are the box in device points from the top left, whatever size the image was downscaled to (`to_points`). The conversion is unit-tested, and a real Vision read of a fixture image checks the boxes.

## D6. A region's boxes are mapped back
With a region of interest Vision's boxes are relative to the region, not the image (measured). `within` places them in the whole screen; a test reads the same fixture whole and by region and compares the boxes.

## D7. Smaller decisions
- `ocr` does not update the session's last-screenshot record, so `--pixels` taps still refer to the last `screenshot`.
- `--region` is one text value, `X,Y,W,H` in device points, refused as `invalid_argument` when malformed or outside the screen.
- No new dependency: `objc2`, `objc2-foundation` and `objc2-core-foundation` were in the lockfile; Vision is linked as a framework and called by selector, as the Simulator driver calls CoreSimulator.

## D8. Busy CoreDevice captures are retried, not serialised
The phone takes one screenshot at a time whatever connection asks, so an on-demand capture met the frame poller's and failed with CoreDevice error 25003 about 1 time in 4. The poller and the on-demand capture use separate connections and tasks; a shared lock would have meant plumbing one through the pollers. The on-demand call is tried again up to 4 times, 150 ms times the try apart (1.5 s in all), on exactly this error, and the poller no longer counts the refusal as a closed connection, which would have reopened it and could have left it out.

## D9. CoreDevice errors read as text
`idevice` words a CoreDevice failure as the `Debug` of the reply's error dictionary, whose `userInfoWithNSSecureCoding` is an archived list of bytes. `describe` decodes the archive and prints `NSLocalizedDescription` with the dictionary's `code` and `domain`; with no decodable archive it says `no description`. It applies to every CoreDevice error. The `code` and `domain` key names are assumed, not seen on a phone.

## D10. The CLI's read timeout counts `defaultTimeout`
A first command on a physical iPhone attaches it first, which took over 30 s over Wi-Fi, while the client's read floor is 30 s. The read timeout now also counts the request's `defaultTimeout` (`MOBIPILOT_DEFAULT_TIMEOUT`), and the 30 s failure says the attach may still be running and the daemon will run the command after it. The 30 s default is unchanged. The alternative, a daemon-side cutoff that skips the command when its client gave up, needs new worker state and would cut off users who set long timeouts on purpose; it was not done.

## Measured
Conditions: a Mac (load varied, at times heavy) and an iPhone SE (iPhone12,8), iOS 18.5, over Wi-Fi and USB. Small samples.
- `ocr` then `tap --points <center of the OCR label>` selected the Shop tab of an installed app.
- OCR of the home screen read 24 text items whose boxes matched the screenshot. Tapping the center of an icon's label there did not open the app (`hit generic`); tapping the icon above it did.
- Warm recognition: `accurate` 104 to 193 ms, `fast` 35 ms (22 of 24 items), a top-half region 65 ms. The screenshot step took 0.74 to 0.97 s on the last run and 2 to 13 s earlier over Wi-Fi.
- The first `ocr` after the Mac recovered from heavy load took 71 s in all, 50.8 s of it recognition, because Vision compiles its model; that exceeds the CLI's 30 s default, so `MOBIPILOT_DEFAULT_TIMEOUT` is needed then.
- While the Mac was overloaded (load 65, swap almost full) Vision failed on every image with `e5rtError`, outside mobipilot too.
- After the retry, 18 screenshots (12 in sequence, 6 in parallel pairs) gave no "already in progress" error; before it about 1 in 4 failed.
- `press home` through `dtuhidd` worked 2 of 3 times, through `MOBIPILOT_IOS_INPUT=runner` 5 of 5. `press` replies Done once `dtuhidd` accepted the event and verifies nothing else.
- On the development Mac, Vision on a 402x874 fixture: `accurate` about 155 ms cold and 20 ms for the bottom half, `fast` about 31 ms; on a dense 2000 px desktop image `accurate` about 280 ms warm and 560 ms cold, `fast` about 115 ms.
