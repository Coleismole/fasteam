# Phase 5 report: starting games and the page of a game

Date: 2027-01-01. Contract: [SPEC.md](SPEC.md), deliveries 5a and 5b. Collections (5c) moved to a later phase.

## Result

**Hushwisp does not start games itself yet.** The whole way is built and works with the mock: cloud saves before and after, conflicts, the
list of saves that are only on this PC, Quit, takeover and the end of Windows. No window shows Play until G-1 to G-8 have passed with
real games and the owner's yes for each start.

**On since the live tests of this phase:** "Start in Steam", and the page of a game with achievements, DLC, launch options and what is
known about its cloud.

| Gate | State | Opens after |
|---|---|---|
| `PROVEN_READ`, reading about games | **open** since R-1 | |
| `PROVEN_HANDOVER`, Start in Steam | **open** since R-3 | |
| `PROVEN_PLAY`, starting games | shut | G-1 to G-8 |
| `PROVEN_ACCEPT`, accepting a licence | shut | G-9 |
| `PROVEN_TEXT`, changing launch options | shut | G-10 |

## Live tests

2027-01-01 (local time), Phase 0 PC, signed in with the owner's library, nobody at the PC. No game was started, no save and no setting
changed by an order of ours. Percentages are shares of the installed games.

| # | Result |
|---|---|
| R-1, reading | Passed. Both rounds equal. App data there for 100%, categories 97%, options 94%, launch text 100%, a licence 47%, a cloud 79%. Exactly one account folder, and it is ours. All games with a cloud have been synchronised on this PC before. No state outside 0 to 8. An accepted licence was found. Achievements have name and text; games without any give no answer within 10 s. Longest look at one game 458 ms in the first round, 27 ms in the second |
| R-3, Start in Steam | Passed with the page "Games" in place of a game. Log-off 51 ms, core closed after 0.3 s, Steam started after that, one Steam only, signed in with the same account, Hushwisp parked |
| R-4, benchmark | Passed with the two gates of R-1 and R-3 open, all budgets kept, numbers below. Somebody touched mouse or keyboard once meanwhile |

| State, real core, signed in | Private working set | Committed | CPU, % of one core | Our wakeups/s |
|---|---|---|---|---|
| Limit | 100 MB | 150 MB | 0.5 (tray) | 1.0 (tray) |
| **Tray** (5 min settle, 5 min window) | **47.1 MB** | 103.9 MB | **0.23** | **0.91** |
| Library open | 53.4 MB | 110.9 MB | 0.24 | 0.90 |
| Window closed again | 47.3 MB | 103.5 MB | 0.23 | 0.90 |

Raw data: [`data/bench-signed-in.json`](data/bench-signed-in.json). Phase 4 measured 47.4 MB and 0.23%.

**What R-1 means for starting games later:**
- For 74% of the games with a cloud all three sources agree that there is one. The others count as unknown, and those games are left
  to Steam.
- There are save folders and rules of a kind that we do not know, and types of launch options that we do not know. Such games are left to
  Steam as well.
- Both numbers of `GetQuota` were the same for every game, so which one is the total is still open.
- Signing in changes Steam's own file of sign-ins, as in the phases before. We never open it.
- Shortly after the sign-in Valve's core synchronised something by itself. Our gate for orders was shut. So notices about a synchronisation that we did
  not order do come, and the machine has to live with them, as it does.

## Not verified

- **Everything about a real start:** G-1 to G-13. The most important one is G-7, Steam opened while a game runs.
- "Start in Steam" with a real game link.
- Whether the number of running games lags behind the notices (G-1). The code waits until both agree.

## Reviews

Six reviews of the code, three of them about the question how a save could be lost. What they found is fixed, but for two points that
were refused or narrowed with a reason. The most important:

- A start whose notices came out of step was taken as finished, and its save as safe.
- A save that was made without a connection could leave the list of unsaved games without any upload.
- A full disk together with a crash lost the entry of an unsaved game.
- At the end of Windows, and at a sign-out together with a takeover, the step after the game was left out.
- An upload that failed during a takeover was told to nobody.
