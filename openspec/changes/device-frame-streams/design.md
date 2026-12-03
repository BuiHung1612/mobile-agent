# Design

- **No decoding.** scrcpy packets only signal change; their hash mixes a sequence number. A static screen sends few packets, so the signal can lag; screenshots remain the truth.
- **Camera stream is lossy.** Change is judged on a 64-cell thumbnail with a threshold, so compression noise and the status bar do not count.
- **Unverified on hardware.** Both streams were tested against fakes and synthetic data only; no phone was attached. The Web Inspector read was verified live on a booted Simulator.
- **`get page` target.** `get` no longer requires `target`; only `page` omits it.
