# Phase 2 report: sign-in, library and covers

**In progress.** Live tests L-1 to L-4 are done. L-5 has run, and its two fixes are not measured with the real core yet. L-6 to L-10 are not done. Contract: [SPEC.md](SPEC.md).

## Live tests

2026-12-30, Phase 0 PC, Steam client 1797911173, stock Steam closed. L-1 to L-3 signed out with commit 857b243, L-4 and L-5 with fd73356. One run each.

| # | Result |
|---|---|
| L-1 | Passed. Signature check before loading: 205 ms. Check of all loaded Valve modules: 246 ms, all valid. Core ready after 0.6 s. Clean Quit. Stock Steam then signed in by itself and needed no repair |
| L-2 | Passed, all budgets kept. Numbers below |
| L-3 | Passed. Valve accepted our user agent. A new code came every 20 to 21 s (three seen). 15 calls, all HTTP 200 and result 1. Cancel worked, and nothing was stored |
| L-4 | Passed. The core was signed in 0.8 s after the approval reached fasteam. `client` audience: yes. The saved sign-in is valid for 211 days. `BHasCachedCredentials`: yes before, yes after sign-in, yes after Quit. Log-off took 0.25 s. Stock Steam then signed in by itself with the same account |
| L-5 | Ran without a crash, `overrun` or game update. Signed in from the saved sign-in in 0.5 s. Two readings took 1.38 s and 1.28 s. Of all entries: name 98%, type 98%. Of the listed ones: playtime 100%, last played 22% (0 also means never), art hashed 14%, plain 56%, refused 0%. 8 covers loaded, none failed. `GetNumInstalledApps` equal: **no**. The owner compared playtime and last played of three games with stock Steam: all equal |

- **The core keeps our token, and stock Steam then uses it in place of its own.** Steam's connection log shows it: from L-4 on,
  each sign-in of stock Steam used the token issued at the moment of our QR sign-in. `BHasCachedCredentials` could not show
  this, because it was yes from the start. So a revoke, or removing the device "fasteam", would probably sign stock Steam out.
  `REVOKE_ON_SIGN_OUT` stays false, and the sign-out text and the README now warn about it.
- **Changed after L-5, not yet tried with the real core:**
  - The reading paused at least 15 ms after every 8 ms of work, which was most of the 1.4 s. The pause is gone. If a real
    reading still takes more than 1 s, the fallback of SPEC 7.7 applies.
  - The list now also holds installed apps that the account does not own itself, for example from family sharing. That this
    explains the different total is not confirmed.
- About 30% of the listed entries have no art value and show a tile.
- An earlier try of L-4 ended without a scan after 7 minutes. All polls were answered without an error, Cancel worked, and
  nothing was stored.

## Measured with the real core, signed out

Raw data: [`data/bench-real.json`](data/bench-real.json) and [`data/window-effect.json`](data/window-effect.json).

| State | Private working set | Committed | CPU, % of one core | Our wakeups/s | All thread switches/s |
|---|---|---|---|---|---|
| Limit | 100 MB | 150 MB | 0.5 (tray) | 1.0 (tray) | none |
| **Tray** (5 min settle, 5 min window) | **30.8 MB** | 86.0 MB | **0.22** | **0.91** | 75 |
| Window open | 35.9 MB | 91.8 MB | 0.20 | 0.92 | 75 |
| Window closed again after 11 openings | 30.7 MB | 85.8 MB | 0.21 | 0.90 | 75 |

## Memory, signed in with a real library

One look each in L-5, not a benchmark. L-6 measures this properly.

| State | Private working set |
|---|---|
| Tray, before the library was read | 39.8 MB |
| Library open | 48.7 MB |
| Window closed again | 41.3 MB |

## The busier core

**The busier core of Phase 1 did not come back.** Phase 1 measured 0.62% CPU and 208 switches/s with the window open. Now
two separate measurements gave 0.20% and 0.21% with 75 switches/s, the same as in the tray. A minimised window, a window of
another process and the timer flag made no real difference either. So the window is not the cause by itself, and the cause of
the Phase 1 value is **unknown**. The timer flag is not used in the product.

## Found by CI after the review

- A Sign out that reached the core in the same tick as a start of stock Steam, or as a Quit, was lost: the stored sign-in
  stayed. Fixed, with a test that hits this tick every time.
- The must-fail run for an open library did not fail on GitHub's machine. It now uses a fixed share of CPU time.
