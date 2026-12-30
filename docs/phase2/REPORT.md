# Phase 2 report: sign-in, library and covers

**In progress.** Live tests L-1 to L-5, the benchmark of L-6, and L-7 are done. The network part of L-6 and L-8 to L-10 are not. Contract: [SPEC.md](SPEC.md).

## Live tests

2026-12-30, Phase 0 PC, Steam client 1797911173, stock Steam closed. L-1 to L-3 signed out with commit 857b243, L-4 and L-5 with fd73356, L-6 and L-7 with 31cf3bb. One run each, L-7 two.

| # | Result |
|---|---|
| L-1 | Passed. Signature check before loading: 205 ms. Check of all loaded Valve modules: 246 ms, all valid. Core ready after 0.6 s. Clean Quit. Stock Steam then signed in by itself and needed no repair |
| L-2 | Passed, all budgets kept. Numbers below |
| L-3 | Passed. Valve accepted our user agent. A new code came every 20 to 21 s (three seen). 15 calls, all HTTP 200 and result 1. Cancel worked, and nothing was stored |
| L-4 | Passed. The core was signed in 0.8 s after the approval reached fasteam. `client` audience: yes. The saved sign-in is valid for 211 days. `BHasCachedCredentials`: yes before, yes after sign-in, yes after Quit. Log-off took 0.25 s. Stock Steam then signed in by itself with the same account |
| L-5 | Ran without a crash, `overrun` or game update. Signed in from the saved sign-in in 0.5 s. Two readings took 1.38 s and 1.28 s. Of all entries: name 98%, type 98%. Of the listed ones: playtime 100%, last played 22% (0 also means never), art hashed 14%, plain 56%, refused 0%. 8 covers loaded, none failed. `GetNumInstalledApps` equal: **no**. The owner compared playtime and last played of three games with stock Steam: all equal |
| L-6 | Benchmark passed, all budgets kept, numbers below. No game update started. Network off and on: not tested yet |
| L-7 | Passed. fasteam noticed Steam 0.11 to 0.12 s after its start, was logged off after 0.27 to 0.33 s and had closed its core after 0.65 to 0.82 s. By Steam's log, stock Steam logged on only after that, with the same account, and stayed signed in. After Steam had closed, Resume signed fasteam in again in 1.4 s, and the library was read. Stock Steam then signed in once more. All sign-ins gave result OK. Signing out of stock Steam (6.5) was not tried |

- **The core keeps our token, and stock Steam then uses it in place of its own.** Steam's connection log shows it: from L-4 on,
  each sign-in of stock Steam used the token issued at the moment of our QR sign-in. `BHasCachedCredentials` could not show
  this, because it was yes from the start. So a revoke, or removing the device "fasteam", would probably sign stock Steam out.
  `REVOKE_ON_SIGN_OUT` stays false, and the sign-out text and the README now warn about it.
- **Changed after L-5, confirmed in L-6:** the reading paused at least 15 ms after every 8 ms of work. Without the pause it takes
  0.26 to 0.31 s in the normal build and about 0.5 s in the `attended` build, which had needed 1.3 to 1.4 s. The fallback of
  SPEC 7.7 is not needed.
- **The installed total still differs, very likely for a harmless reason.** The core also counts an app whose state has no
  installed bit. Steam's own files show one such app, an install that was never finished. We show it as not installed.
- After L-5 the list also got the installed apps that the account does not own itself, for example from family sharing. No
  test shows yet that such an app really appears.
- **First run of L-7 stopped early by the test script, not by a fault.** `ActiveUser` was set, then empty, then set again after
  Steam's own sign-in 2 s after its start. The script took the gap for a sign-out. In the second run it waited for a stable value.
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

## Measured with the real core, signed in with a real library

Raw data: [`data/bench-signed-in.json`](data/bench-signed-in.json). One run.

| State | Private working set | Committed | CPU, % of one core | Our wakeups/s | All thread switches/s |
|---|---|---|---|---|---|
| Limit | 100 MB | 150 MB | 0.5 (tray) | 1.0 (tray) | none |
| **Tray** (5 min settle, 5 min window) | **41.0 MB** | 98.5 MB | **0.24** | **0.91** | 88 |
| Library open | 46.2 MB | 104.6 MB | 0.23 | 0.90 | 88 |
| Window closed again after 11 openings | 40.9 MB | 98.9 MB | 0.24 | 0.90 | 88 |

The library was in the window 0.45 s after the window was asked for.

## The busier core

**The busier core of Phase 1 did not come back.** Phase 1 measured 0.62% CPU and 208 switches/s with the window open. Now
two separate measurements gave 0.20% and 0.21% with 75 switches/s, the same as in the tray. A minimised window, a window of
another process and the timer flag made no real difference either. So the window is not the cause by itself, and the cause of
the Phase 1 value is **unknown**. The timer flag is not used in the product.

## Found by CI after the review

- A Sign out that reached the core in the same tick as a start of stock Steam, or as a Quit, was lost: the stored sign-in
  stayed. Fixed, with a test that hits this tick every time.
- The must-fail run for an open library did not fail on GitHub's machine. It now uses a fixed share of CPU time.
