# Phase 3 report: downloads

Date: 2026-12-30. Contract: [SPEC.md](SPEC.md).

## Result

Install, update, verify, uninstall, the queue with pause and order, the speed limit for one run, and the choice of a library folder
work. All live tests passed, so the three gates `PROVEN_LICENCE`, `PROVEN_DOWNLOAD` and `PROVEN_UNINSTALL` are open. No installed game
of the owner changed in any test. Signed in with a real library, the tray needs **46.6 MB** and **0.22%** of one core.

**Not verified:**
- a real game. All orders went to one test app of Valve (well below 500 MB). Large downloads, several depots, DLC and games with an
  uninstall program of their own were not tried.
- an update. `Go` was only used to continue an install, which is the same call.
- the brake against a download that the core starts by itself. It never happened. `hold` stopped our own downloads in each of 6 tries.
- the refusals before an uninstall (shared content, damaged lists) with the real core. They were tested with made-up files only.
- quit, takeover or a crash during an uninstall, a lost connection during a download, a full disk, a sleeping drive.

**Left for the parity phase:** moving games, adding and removing library folders, DLC and beta choice, accepting licences in fasteam,
auto-update rules, removing a half-finished install, backups, workshop content.

## Live tests

2026-12-30 (local time), Phase 0 PC, stock Steam closed, nobody at the PC. T-1 with commits 06d12ba and 2adff5c, T-2 with 06d12ba, the
others with 2adff5c. The owner agreed to the test app.

| # | Result |
|---|---|
| T-1 | Passed, twice. Reach `Change`. Of all installed apps: folder equal to the `.acf` 100%, size equal 100%, `config/installdir` equal 100%, all manifests whole. Every installed app passes all checks before an uninstall, without 228980, which other apps need. Licence keys found: yes, also on DLC. State 0 or 1 for 100% of the apps that are not installed. Longest `facts` 96 ms, longest check before an uninstall 38 ms. A test app fits. No app and no folder changed |
| T-2 | Passed. 15 min signed in: the core started nothing by itself, so the brake never had to act. 0.90 own wakeups/s. No app and no folder changed |
| T-3 | Passed, two rounds. Install, pause after 5 s, go on, verify, verify with a pause at once, uninstall: all finished with code 0. Quiet 50 to 152 ms after each `hold`. Size on disk 100% of the size asked for. Our own file in the game folder was kept both times, the app was gone. Longest core step during an uninstall 1 ms. Stored speed limit unchanged in a new process |
| T-4 | Passed. Quit at 50%: downloads stopped in 0.15 s, the whole Quit took 0.4 s. Stock Steam then finished the install by itself without an error, and `clean` removed it |
| T-5 | Passed. Stock Steam started at 50%: noticed at once, stopped after 0.15 s, logged off after 0.26 s, core closed after 0.6 s. Stock Steam stayed signed in with the same account, finished the install, and `clean` removed it |
| T-6 | Passed, all budgets kept, numbers below |

- **Tick:** the average rate was 1.12 MB/s with 250 ms and 1.21 MB/s with 1100 ms. The app is too small to tell them apart, so the
  tick stays at 250 ms while a job runs.
- **After a pause the core still names error 4** right after the next order. It means "interrupted", and the job goes on.
- **Memory after downloads:** 5 minutes later the process had 146.5 MB committed, with a limit of 150 MB for the idle tray. Without a download
  it was 104.4 MB. The core seems to keep memory from the transfer. The private working set was not recorded there. CPU was 0.33% while
  other builds ran on the PC, own wakeups 0.91/s.
- **T-2 did not prove the brake**, because nothing started by itself.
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
