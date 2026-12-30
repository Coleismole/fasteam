# Phase 1 report: app skeleton with an always-loaded core

Date: 2026-12-29. Same PC and Steam build as Phase 0. Contract: [SPEC.md](SPEC.md).

## Result

The skeleton works with Valve's real core and is inside every budget. It has a tray program that hosts the core, a
window program that ends when closed, a checked link between them, logs that cannot hold private data, and a GitHub
build that fails when a budget is missed. There is no sign-in, library, download or launch yet.

## Measured with the real core, signed out

`fasteam-bench run --core real`, release build, stock Steam closed. Raw data: [`data/bench-real.json`](data/bench-real.json).

| State | Private working set | Committed | CPU, % of one core | Our wakeups/s | All thread switches/s |
|---|---|---|---|---|---|
| Limit | 100 MB | 150 MB | 0.5 (tray) | 1.0 (tray) | none |
| **Tray** (5 min settle, 5 min window) | **30.9 MB** | 87.1 MB | **0.23** | **0.91** | 75 |
| Window open (30 s settle, 1 min window) | 33.9 MB | 90.4 MB | 0.62 | 0.92 | 208 |
| Window closed again after 11 openings | 30.7 MB | 86.6 MB | 0.22 | 0.92 | 75 |

- **Signed out is the easy case.** In Phase 0 the core took about 10 MB more when signed in (32.5 against 40.6 MB in the
  test program). Expect about 40 MB in the tray after sign-in. That must be measured again.
- **An open window raises CPU to 0.62%**, almost three times the tray value. The budget covers the tray only, so this is
  not a miss. With the mock core an open window costs 0.02%, so the extra work appears to be in Valve's core. The cause
  is not known.
- One run on one PC.

Download: 5.5 MB zip (limit 25 MB). It is not signed, because there is no certificate yet.

## Stock Steam opened while fasteam runs

Tested once. fasteam noticed Steam 0.13 s after it started, released the core 0.23 s later, and restarted itself without
the core, at 1.5 MB. For about 0.4 s both had a core loaded. Stock Steam signed in by itself, its registry entry was
correct, and it needed no repair. This covers the registry gap found in Phase 0 only for a signed-out core.

## Review

Three reviewers, one fixer and one checker worked on the code after it was written. All must-fix and should-fix findings
are fixed. The most important:

- A hung core could not be quit. Now a warning appears after 10 s, and only a second Quit forces the end.
- Quitting or starting during a shutdown or hand-over could be lost. A test now tries Quit at 25 moments.
- A locally built zip contained the Windows user name in the program file.

**One limit was changed.** The wakeup limit first counted thread switches, which also include Windows interrupting a
running thread, so it failed at random. It now counts our own wakeups, still with a limit of 1.0 per second. Thread
switches have a separate limit of 5.0 with the mock core, as a guard against hidden threads.

## Not tested

- Anything signed in: friends presence at one core step per second, log-off, hand-over while signed in.
- Resume after stock Steam closes, with the real core (tested with the mock only).
- Sleep and wake, an Explorer restart, and signing out of Windows while fasteam runs.
- Running for hours. Display scaling other than 100%. The look of tray menu and balloons.

## To do before sign-in is added

- Keep stock Steam's "active user" registry value when a signed-in core hands over.
- Decide whether to check Valve's signature on its files before loading them.
- Find out why an open window makes the core busier.

## Open questions for the owner

1. **Licence** for our own code. Without one, nobody else may reuse it.
2. **Name.** It contains part of "Steam". Changing it is cheapest before a public release.
