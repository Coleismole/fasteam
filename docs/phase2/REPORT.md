# Phase 2 report: sign-in, library and covers

**In progress.** Live tests L-1 to L-3 are done, L-4 to L-10 are not. Contract: [SPEC.md](SPEC.md).

## Live tests

2026-12-30, Phase 0 PC, Steam client 1797911173, commit 857b243, signed out, stock Steam closed. One run each.

| # | Result |
|---|---|
| L-1 | Passed. Signature check before loading: 205 ms. Check of all loaded Valve modules: 246 ms, all valid. Core ready after 0.6 s. Clean Quit. Stock Steam then signed in by itself and needed no repair |
| L-2 | Passed, all budgets kept. Numbers below |
| L-3 | Passed. Valve accepted our user agent. A new code came every 20 to 21 s (three seen). 15 calls, all HTTP 200 and result 1. Cancel worked, and nothing was stored |

## Measured with the real core, signed out

Raw data: [`data/bench-real.json`](data/bench-real.json) and [`data/window-effect.json`](data/window-effect.json).

| State | Private working set | Committed | CPU, % of one core | Our wakeups/s | All thread switches/s |
|---|---|---|---|---|---|
| Limit | 100 MB | 150 MB | 0.5 (tray) | 1.0 (tray) | none |
| **Tray** (5 min settle, 5 min window) | **30.8 MB** | 86.0 MB | **0.22** | **0.91** | 75 |
| Window open | 35.9 MB | 91.8 MB | 0.20 | 0.92 | 75 |
| Window closed again after 11 openings | 30.7 MB | 85.8 MB | 0.21 | 0.90 | 75 |

**The busier core of Phase 1 did not come back.** Phase 1 measured 0.62% CPU and 208 switches/s with the window open. Now
two separate measurements gave 0.20% and 0.21% with 75 switches/s, the same as in the tray. A minimised window, a window of
another process and the timer flag made no real difference either. So the window is not the cause by itself, and the cause of
the Phase 1 value is **unknown**. The timer flag is not used in the product.

## Found by CI after the review

- A Sign out that reached the core in the same tick as a start of stock Steam, or as a Quit, was lost: the stored sign-in
  stayed. Fixed, with a test that hits this tick every time.
- The must-fail run for an open library did not fail on GitHub's machine. It now uses a fixed share of CPU time.
