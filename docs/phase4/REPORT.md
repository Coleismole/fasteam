# Phase 4 report: friends, chat, notices and web views

Date: 2026-12-31. Contract: [SPEC.md](SPEC.md).

## Result

Built: the friends list with state, game and picture; one-to-one chat with history and unread counts; the choice of the own state;
notices; and Steam's web pages in a program of their own, `fasteam-web.exe`.

With the real core, a build today shows the friends list, unread counts and the history of a chat, and opens web pages. **Writing and the
own state are built, but switched off**: nobody has tried them with a real account, and a mistake there would reach other people.

| Gate | State | Opens after |
|---|---|---|
| `PROVEN_LINK`, the connection for messages | **open** since S-2 | |
| `PROVEN_STATE`, showing the own state to friends | shut | O-1, with the owner |
| `PROVEN_CHAT`, sending and marking as read | shut | O-2, with the owner |

**Not verified:**
- everything in O-1 to O-5: what friends really see, a real text, signing in to the web view, payment pages, balloons on a real screen.
- the history of a chat with the real core. It can be opened now, but no test has loaded one, because it is private.
- a pushed message with the real core. None came during S-2.
- a real input method (Japanese, Chinese, Korean) and a real screen reader. Both were only simulated.
- pictures of friends from the real server.
- the real browser inside the host tests on GitHub. It does not start on their hidden desktop (error 1400). The benchmark opens the same
  page through the host there, and the test passes on the PC of Phase 0.

## Live tests

2026-12-31 (local time), Phase 0 PC, stock Steam closed meanwhile, nobody at the PC. Nothing was announced and nothing was sent. S-1, S-2
and S-5 with commit b94927c. The friends list and the unread counts of the account were read into memory, no history of a chat.

| # | Result |
|---|---|
| S-3, web pages | Passed, commit bb1791a. Three rounds of six public pages, signed out: all 18 as expected, all browser processes in our job every time. Closing took 1.3 s and 2.0 s until everything had ended, and the folder was deleted in under 0.1 s. In the third round the host was killed with the page open: no process was left. Its folder stays until the next start, as designed. Highest memory of a view: 792 MB. Stock Steam signed in again by itself |
| S-1, friends list | Passed. Reach `Read`. The list was there 50 ms after the sign-in, a full read takes 5 ms. A name for 100% of the rows, a picture for 82%, no unknown relationship. **Nobody had a state other than offline**, also 5 minutes later. So friends probably show no state until we announce one, as expected. The window now says "State not known" instead of "Offline" while we announce nothing |
| S-2, connection | Passed. The connection was ready 52 ms after the sign-in, the first message was 5501, and our buffer stayed intact. The request for unread counts came back with code 1 and could be read completely. 10 minutes in the tray: the state of the own account did not change, and nobody listened on the two ports of Steam. **No message was pushed in that time**, so its number (146 or 147) and the reading of a pushed message are still unproven. Quit took 0.4 s |
| S-4, benchmark | Passed with the code of commit b73648d, all budgets kept, numbers below. Nothing announced, connection ready all the time |
| S-5, handing over | Passed. With the connection ready and a page of the store open, stock Steam was started. Noticed after about 0.2 s, logged off 0.18 s later, core closed 0.4 s after the notice. All 7 processes of the web view were gone, and so was the folder after the start of the successor. Stock Steam signed in with the same account |

S-3 did not record whether a page looked for a Steam on this PC. WebSockets get through our filter, as the README says.

## Measured with the real core, signed in with a real library

Raw data: [`data/bench-signed-in.json`](data/bench-signed-in.json). One run, nothing else was compiling.

| State | Private working set | Committed | CPU, % of one core | Our wakeups/s |
|---|---|---|---|---|
| Limit | 100 MB | 150 MB | 0.5 (tray) | 1.0 (tray) |
| **Tray** (5 min settle, 5 min window) | **47.4 MB** | 104.4 MB | **0.23** | **0.91** |
| Library open | 54.4 MB | 112.7 MB | 0.23 | 0.90 |
| Window closed again after 11 openings | 48.0 MB | 104.9 MB | 0.24 | 0.90 |

Phase 3 measured 46.6 MB and 0.22% in the tray, so friends and their connection cost under 1 MB there. Not measured with the real core: the
tray after a web view, an open chat, and the tray while a state is announced (O-5).

## Measured with the mock core

CI run of commit 23c0a25 on GitHub's machine. This is only our own overhead. Every limit is kept.

| State | Private MB | Committed MB | CPU, % of one core | Own wakeups/s |
|---|---|---|---|---|
| Tray, friends ready (`fr-tray`) | 1.4 of 5 | 1.9 of 8 | 0.01 of 0.1 | 0.90 of 1 |
| Friends open (`fr-open`) | 12.5 of 24 | 15.0 of 32 | 0.05 of 0.5 | 1.35 |
| A chat open (`chat-open`) | 10.5 of 24 | 13.4 of 32 | 0.30 of 0.5 | 4.10 of 5 |
| Web window open, page built in (`web-open`) | 74.3 | 114.2 | 0.19 | 0.90 |
| After 10 web windows (`web-after-real`) | 1.4 of 5 | 2.3 of 8 | 0.01 of 0.1 | 0.90 of 1 |

- An open chat first made about 8 own wakeups per second, with a limit of 5. Reasons: each changed friend woke the main thread, too.
  Changes are now handed on at most once per 2 s, and an open chat ticks every 300 ms instead of 250. Now about 4 per second.
- The must-fail run with 2,000 friend changes per second no longer broke the CPU limit on GitHub's machine. A fixed share of CPU time
  took its place.

## Reviews

Eight reviews by agents that had not written the code, four of them about the window. The later ones found faults in the fixes
of the earlier ones, so the last fixes were kept small. No review has looked at the last ones. The most important findings, all fixed:

- An Enter meant for another button could send a half-written text to the friend. A fix of the round before had brought it in.
- Messages could be marked as read on all devices with nobody there, in three ways.
- After an error the user could still be shown online while the window said that nothing is shown.
- Messages that came during a sign-out could show up under the next account.
- A web page could change its address so that the host in our top line was no longer known.
- "Bring to front" loaded the page again, and a click elsewhere could throw a payment page away.
- A chat whose history failed stayed on "Loading messages..." for ever, and a text that was sent then vanished from view.

## Left

**With Valve's web chat:** groups, voice, pictures and stickers. **On Steam's pages:** adding and removing friends.
**For the parity phase:** "is typing", friend groups, own nicknames, "last online", Busy or Away by hand, links in a chat that can be
clicked, toasts with buttons.

The checklist in [PARITY.md](../phase5/PARITY.md) still shows the state before this phase. It is brought up to date with Phase 5.
