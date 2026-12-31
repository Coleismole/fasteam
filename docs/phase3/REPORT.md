# Phase 3 report: downloads

**In progress.** T-1, T-2 and T-6 are done, T-3 to T-5 are not. Contract: [SPEC.md](SPEC.md).

## Where it stands

Install, update, verify, uninstall and the queue are built and work with the mock. **With the real core all of them are
switched off** (`PROVEN_LICENCE`, `PROVEN_DOWNLOAD` and `PROVEN_UNINSTALL` are false) until T-3 has shown them. In use with the
real core are the brake against updates that Steam's core starts by itself, and the read-only views.

T-3 to T-5 install and remove one of Valve's test apps. The owner agreed to that on 2026-12-30. They cannot start yet: Steam
on his PC has an install that was never finished, and our switch for downloads could make the core go on with it.

## Live tests

2026-12-30 (local time), Phase 0 PC, stock Steam closed, nobody at the PC. T-1 with commits 06d12ba and 2adff5c, T-2 with 06d12ba, T-6
with 2adff5c.

| # | Result |
|---|---|
| T-1 | Passed, twice. Reach `Change`. Of all installed apps: folder equal to the `.acf` 100%, size equal 100%, `config/installdir` equal 100%, all manifests whole. Every installed app passes all checks before an uninstall, without 228980, which other apps need. Licence keys found: yes, also on DLC. State 0 or 1 for 100% of the apps that are not installed. Longest `facts` 96 ms, longest check before an uninstall 38 ms. A test app fits. No app and no folder changed |
| T-2 | Passed. 15 min signed in: the core started nothing by itself, so the brake never had to act. 0.90 own wakeups/s. No app and no folder changed |
| T-6 | Passed, all budgets kept, numbers below |

- **The brake is not proven by T-2.** Nothing was started, so nothing was stopped. T-3 has to show that `hold` stops a real download.
- The first run of T-1 said that not every app could be uninstalled. The reason was 228980, which is refused on purpose. The test now
  leaves it out and names the reason for others.

## Measured with the real core, signed in with a real library

Raw data: [`data/bench-signed-in.json`](data/bench-signed-in.json). One run.

| State | Private working set | Committed | CPU, % of one core | Our wakeups/s |
|---|---|---|---|---|
| Limit | 100 MB | 150 MB | 0.5 (tray) | 1.0 (tray) |
| **Tray** (5 min settle, 5 min window) | **46.6 MB** | 104.4 MB | **0.22** | **0.91** |
| Library open | 53.3 MB | 112.4 MB | 0.22 | 0.90 |
| Window closed again after 11 openings | 47.0 MB | 104.5 MB | 0.22 | 0.90 |

Phase 2 measured 41.0 MB in the tray. We do not know how much of the 5.6 MB is ours and how much the core varies from run to run.

## Reviews

Eight reviews by agents that had not written the code. The most important findings, all fixed:

- An uninstall can reach further than the clicked game: Steam's core also removes apps that were only kept for it. Now refused.
- A damaged list of files makes the core delete the whole game folder. The checksums are compared first.
- The second click of a double click hit the button of another game, because the list had moved. Such clicks are ignored for 500 ms.
- Quit was possible in the middle of an uninstall if the sign-in was lost at that moment.
- A mark against crash loops could be cleared too early.
