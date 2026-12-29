# Phase 0 report: can Rust host Valve's Steam core?

Date: 2026-12-29. Machine: Windows 11 Pro (build 26300), 6 logical CPUs, 32 GB RAM.
Steam client package 1797911173 (`steamclient64.dll` 11.36.18.21).

## Answer

**Yes for hosting the core, signing in, reading the library, launching a DRM-wrapped game and unlocking an
achievement. No for a usable overlay.** A small Rust program did this with Valve's unmodified
`steamclient64.dll`, with no `steam.exe` and no Chromium running.

**Recommendation: option A, the hybrid as planned**, if the owner accepts the open points under
[Decisions needed](#decisions-needed).

- The 100 MB idle target is **met on private working set** (40.6 MB for the core). On **committed memory** the core
  alone already takes 97.7 MB, so the finished app would miss it. Which one counts is a decision, not a measurement.
- Nobody has shown a working overlay outside Valve's own client. Plan as if option A may never have one.
- "No wakeups faster than 1/s" is not reachable while Valve's core stays loaded. A variant that loads it only on
  demand could reach it, at a cost.

## Measured numbers

One script for every row: [`tools/measure.ps1`](../../tools/measure.ps1). RAM is private working set, summed over
all matched processes, read at the end of the window. 1 MB = 1,048,576 bytes. Raw data: [`data/`](data/).

| State | Private working set | Committed | CPU, % of one core | Context switches/s |
|---|---|---|---|---|
| Stock Steam, signed in, in tray (5 min window) | **458.6 MB** | 1,227.8 MB | 0.91 | 349 |
| of which `steamwebhelper` (Chromium, 8 processes) | 418.8 MB | 1,066.8 MB | 0.38 | 152 |
| of which `steam.exe` | 37.7 MB | 152.5 MB | 0.51 | 190 |
| of which `SteamService` | 2.1 MB | 8.5 MB | 0.03 | 6 |
| **Hosted core, signed in, idle (5 min settle + 5 min window)** | **40.6 MB** | 97.7 MB | **0.32** | **91** |
| Hosted core, not signed in (49 s window) | 32.5 MB | 95.8 MB | 1.21 | 138 |
| Hosted core while a game runs (23 s window) | 43.3 MB | 107.9 MB | 1.33 | 150 |
| Hosted core plus Valve's overlay process, in game (23 s window) | 55.9 MB | 156.6 MB | 1.60 | 220 |

Our loop called the core once a second in the idle row and 20 times a second in the last three.

Disk, stock Steam without games: **3,077 MB** (program files 1,226, of which Chromium 685; caches 977; web cache in
the user profile 455; user data 419). The spike executable is 0.3 MB.

UI toolkits, one window with a 2,000-row list (33 s window). iced has no virtualised list, so its figure includes
laying out every row:

| Toolkit | Renderer | Private working set | Committed | Executable |
|---|---|---|---|---|
| Slint 1.19.1 | software | 5.1 MB | 5.8 MB | 8.3 MB |
| iced 0.14.0 | tiny-skia (software) | 23.6 MB | 24.6 MB | 2.4 MB |
| egui/eframe 0.38.1 | glow (OpenGL) | 93.3 MB | 128.5 MB | 4.0 MB |

### How to read these

- **Windows trims idle processes**, so private working set can flatter any program. That is why committed memory is
  listed. Neither the spike nor the script trims anything.
- Context switches only approximate wakeups: they also count preemption.
- The stock row follows a game session in the same Steam run. Just before that game started, the same Steam idled at
  500 MB private and 1,071 MB committed, so expect a spread of about 10%.
- Files kept but not used for conclusions: `stock-run1-not-idle.json` (a game was started during it) and
  `hosted-core-signed-in-idle-1s.json` (42.7 MB, 0.43%, 94/s; code was being compiled on the PC at the time).
- One PC, one account with a large library, one run per row. Nothing was measured over hours or during downloads.
- The Steam service was not running during the hosted idle run. It starts when a game launches (about 2 to 5 MB).
- Stock Steam was started by hand seconds before the hosted idle run ended. That row uses the last sample before it;
  see the correction in `hosted-core-signed-in-idle-clean.json`.

### Where the wakeups come from

In the clean idle run the process switched about 91 times a second. Two threads made about 24 and 20 of those and at
least ten more made about 4 each, which looks like fixed timers. Our own thread was not among the twelve busiest. So
nearly all of it comes from Valve's core, which we must not patch. Stock `steam.exe` alone does about twice as many.

### Realistic floor

- **RAM, resident core: about 45 to 50 MB private working set** for an idle core with no downloads, chat or cloud
  activity, plus a tray icon in the same process and the UI process fully exited. The tray part is an estimate. An
  open Slint window added 5 MB in the test, before cover art.
- **CPU:** 0.32% of one core, inside the 0.5% target.
- **On-demand variant (A2, untested):** keep only a small tray process at idle and start the core for launches,
  downloads or chat. Starting the core took 0.3 to 0.4 s and resuming a sign-in under 1 s more. This could meet all
  idle targets on any metric. The cost: no friends presence, notifications or background updates while the core is
  off, and the core must stay up as long as any game runs.

## Valve files required

Observed in one signed-in idle session; not proof of a minimum set. All come from the user's own install, so our own
download can stay well under 25 MB. Source: [`data/valve-files.json`](data/valve-files.json).

| Files | Size | Needed for |
|---|---|---|
| `steamclient64.dll` | 28.1 MB | The core |
| `video64.dll`, `libavcodec-62.dll`, `libavformat-62.dll`, `libavutil-60.dll`, `libswscale-9.dll`, `libavfilter-11.dll`, `libswresample-6.dll` | 23.2 MB | Loaded by the core (video and streaming) |
| `SDL3.dll`, `libusb-1.0.dll` | 3.3 MB | Loaded by the core (controllers) |
| `tier0_s64.dll`, `vstdlib_s64.dll`, `crashhandler64.dll` | 1.7 MB | Loaded by the core |
| **Loaded by the core, 13 files** | **56.3 MB** | |
| `GameOverlayRenderer64.dll`, `gameoverlayui64.exe`, `bin\gameoverlayui.dll` | 9.6 MB | Overlay |
| `bin\SteamService.exe`, `bin\steamservice.dll` | 8.7 MB | Steam service |
| `steamclient.dll`, `tier0_s.dll`, `vstdlib_s.dll`, `GameOverlayRenderer.dll`, `bin\x86launcher.exe`, `bin\x64launcher.exe` | 24.9 MB | Expected for 32-bit games and helpers; not exercised |

## What was tested

Each was observed on this PC. Redacted output: [`data/transcript-redacted.txt`](data/transcript-redacted.txt).

| Claim | Result | Evidence |
|---|---|---|
| Rust hosts the core on Windows 11 | **Works** | Ready in 0.3 to 0.4 s; the core registered our process as the running Steam |
| QR sign-in | **Works** | Three times, signed in under 1 s after approval on the phone; no browser involved |
| Stay signed in | **Works** | Our own token, encrypted with DPAPI, signed in on two later starts |
| List owned and installed apps | **Works** | Same totals and types as stock Steam |
| Launch a game with Steam's DRM wrapper | **Works** | One unmodified single-player game ran to its menu and into play |
| Achievements | **Works locally** | One unlocked in play and was written to Steam's stats file with nothing pending |
| Overlay | **Fails** | It loads and captures input on Shift+Tab, but draws nothing |
| Stock Steam unharmed afterwards | **Yes, with one gap** | Started signed in, same library, no repair. See the registry note under Lessons |
| Attach to a *running* stock Steam (option B's channel) | **Works, read-only** | Login state and app lists read; no launch was tried this way |

### Two findings that lower the risk of option A

1. **Most method positions can be found by name at runtime.** Valve's internal interfaces move between updates;
   public headers from September were already wrong for one call the spike needs. The DLL still names its interface
   methods, so the spike looks them up by name and checks the object's class first. Limits: the engine table has few
   names, so its positions come from public headers. The spike refuses a build whose table size or five named anchor
   methods differ. A method that keeps its name but changes its parameters would not be caught.
2. **Why the overlay does not load in other projects.** Two similar projects list it as not working. In this test
   the core only loaded `GameOverlayRenderer64.dll` once a copy sat beside *our* program; it then started
   `gameoverlayui64.exe` itself. The panels are still missing: evidence points to `steamui.dll` and Chromium drawing
   them.

## What was not tested

- **Cloud saves.** Stock Steam's UI layer runs cloud sync, shader, install-script, EULA and conflict steps before a
  launch. Calling the core's launch directly skips that sequence. The core logged a cloud check at launch but no
  upload after exit (this game may not use cloud saves). **Until tested, treat this as a risk of lost saves.**
- Installing, updating, verifying and moving games; the download queue.
- VAC and other anti-cheat, on purpose. The one project that mentions VAC calls it unsupported.
- Friends, chat, voice, Remote Play, recording, broadcasts, Workshop, Family Sharing, Big Picture. Whatever Valve
  builds in web technology must be rebuilt or opened in WebView2.
- Whether the achievement reached Valve's servers.
- Username/password sign-in, and token expiry or renewal.
- Long-run stability, sleep/resume, network loss, and updating Valve's files without `steam.exe`.
- Text in non-Latin scripts, input methods and screen readers in Slint.

## Lessons for the design

- The core must outlive every game it started. Closing it while the game was quitting hung the game, which then had
  to be ended by force. The spike now refuses to quit while a game runs.
- A launch is silently dropped while the core is still clearing the previous run of that game.
- At least 69 internal methods are unsafe when called from *outside* the process that owns the core, and the DLL does
  not block them. Any attach mode needs our own deny-list.
- Never run two cores on one install. The spike refuses to start beside `steam.exe` or a second copy of itself, but
  nothing stops the user from opening stock Steam *afterwards*. That happened once here: Valve's servers moved the
  session to stock Steam, which kept working, but our core cleared its "active user" registry value on the way out.
  The product must watch for this, hand over at once and leave the registry consistent.

## Legal and terms of service

Not legal advice. Read on 2026-12-29; the agreement was last revised 2026-09-10.

- The [Subscriber Agreement](https://store.steampowered.com/subscriber_agreement/) counts the Steam client as covered
  content. Section 4.B can be read to bar unauthorised software that interacts with or controls Steam's processes or
  interface; it sits under a "Cheating" heading, so a narrower reading is arguable. Section 2.G bars reverse
  engineering, except where law allows it, and emulating Valve's protocols.
- **2.G may reach option A too.** The spike's QR sign-in is our own code talking to Valve's sign-in service and
  identifying as a Steam client. Valve's core could possibly run that exchange itself; untested.
- Valve's [support page](https://help.steampowered.com/en/faqs/view/4F62-35F9-F395-5C23) lists using an unauthorised
  ("hacked") Steam client, under piracy or hacking, as grounds for restricting accounts, possibly all accounts one
  person owns. Whether Valve would apply that to a clean front end is unknown.
- **Signals.** Against: in October 2024 Valve removed the Steam store page of Junk Store, a third-party plugin, and
  support reportedly said it does not support apps that change the client (from the developers' account; no account
  action was reported). For: no public case of a ban for this alone was found, and no notice against comparable
  projects in GitHub's public takedown archive. That suggests tolerance, not permission.
- **Method.** Two research topics and one checker read machine code from parts of the user's own DLL. The agreement
  names disassembly. The spike relies on method names, engine positions from public headers, and parameter forms that
  public projects also document. Nothing was patched, and no Valve code or binary is in this repository.
- The project name contains part of "Steam". Valve's brand rules restrict prominent use of its marks, so a different
  public name is safer.

## Options compared

| | A: hybrid | B: keep `steam.exe`, replace the UI | C: protocol only |
|---|---|---|---|
| Idle RAM | about 45-50 MB private working set | about 40 MB for `steam.exe` and its service, measured with Chromium still running, plus ours | not measured |
| Chromium | Never started | No supported way to remove it | Never started |
| DRM and Steamworks games | Proven for one game | Yes (stock) | Not on its own |
| Overlay | None shown to work | Breaks without Chromium | None |
| Main risk | Internal interfaces change; cloud; anti-cheat | Steam restarts Chromium, and needs it for first sign-in and for launch steps | Fails the "all functionality" requirement |

**Why A over B.** RAM alone does not separate them. The difference is Chromium. Valve removed the switch that turned
it off. Most tools that suppress it load a DLL into Steam or swap its files, which the project rules forbid. One tool
only suspends it from outside, but then its memory stays committed (about 1,067 MB here), Steam's window, store and
chat freeze, and it must be resumed for each launch. Option A never allocates that memory.

**C is not recommended.** It cannot run Steamworks or DRM games by itself, so it drops a stated requirement. It will
not be started without the owner's explicit sign-off.

**UI choice: Slint with its software renderer**, in a separate process that exits when the window closes. It used the
least memory by a wide margin. Its royalty-free licence requires a visible attribution.

## Decisions needed

1. **Go ahead with option A?** Every user would carry the account risk above, not only testers. This includes our own
   sign-in code, which is C-style protocol code inside A.
2. **What does "100 MB" measure?** Suggested: private working set summed over every process we start, no trimming,
   with a separate limit of 150 MB on committed memory.
3. **Resident or on-demand core?** Resident keeps friends and updates live but needs the wakeup target limited to
   *our* code. On-demand could meet every idle target but loses background features.
4. **Overlay.** Is option A acceptable if it never has one? Drawing our own inside a game may conflict with the rule
   against modifying games.
5. **Anti-cheat games.** Accept handing VAC-protected games to stock Steam unless testing shows they work?

If approved, cloud-save safety should be tested before launching is offered to anyone.

## Prior art checked

| Project | Status found | Use |
|---|---|---|
| OpenSteamClient / OpenSteamworks (MIT) | Frozen; pinned to an April 2025 client | Reference |
| m4dEngi/open-steamworks | Updated September 2026 | Method signatures |
| Madeira Dock (GPL-3.0) | Reports hosting the core on Windows; no overlay | Facts only, no code used |
| SLSsteamclient (AGPL-3.0) | Reports hosting the core on Linux; no overlay | Facts only, no code used |
| steam-vent (MIT) | Active; no QR sign-in | Not needed so far |
| steamroom (MIT/Apache-2.0) | Active; QR and depot downloads | Candidate helper |
| SteamKit2 (LGPL-2.1) | Active | Protocol reference |
| DepotDownloader, node-steam-user | Active; last changed December 2025 | Protocol reference |

How this was checked: nine research agents (four topics, each attacked by a second agent, then one critic) and three
independent reviewers of this report, its data and the spike's code. The reviewers found the compile-time problem in
the first idle run and several overstatements; this version includes the corrections.
