# hushwisp

An unofficial, lightweight desktop client for Steam on Windows, written in Rust. It was called fasteam until the end of 2026. It shows its library, friends and
downloads without a browser. Only Steam's web pages need one: they open in a program of their own, with the browser part
of Windows, and nothing of it stays in memory when that window closes.

**Status: early test version, for people who accept the risks below.** It has a tray icon that keeps Valve's core loaded, and a window with sign-in, a
list of your games and of the others that are installed on the PC, friends with chat, downloads, and doors to Steam's web
pages. Sign-in by QR code, the library and the hand-over to stock Steam are tested with a real account. Not tested with
one: signing in by password, which is therefore hidden, signing out and in again, and a lost internet connection.
The installer was tried on throwaway machines and on one normal PC. Updating was tested on throwaway machines only.

**Installing, updating, verifying and uninstalling games work, but are new.** With the real core they were tested with one small
test app of Valve, not with a large game. They work only with Steam versions that hushwisp knows.

**With the real core, chats can be read, but not answered. Writing, and showing your state to friends, are built but
switched off** until live tests have shown that they are safe. Until then they work only with the mock core described below.

**hushwisp does not start games yet.** Starting them, with the cloud saves before and after, is built and works with the mock
core. It stays switched off, and no window shows a Play button, until live tests have shown that no save is lost. Accepting a
licence and changing launch options are switched off as well. **"Start in Steam" works**: hushwisp gives way, and Steam starts
the game. The page of a game shows its achievements, DLC, launch options and what is known about its cloud.

What it should do is in the specifications of [Phase 1](docs/phase1/SPEC.md), [Phase 2](docs/phase2/SPEC.md),
[Phase 3](docs/phase3/SPEC.md), [Phase 4](docs/phase4/SPEC.md), [Phase 5](docs/phase5/SPEC.md) and
[Phase 6](docs/phase6/SPEC.md). What Steam's own client can do and hushwisp cannot is in the
[parity checklist](docs/phase5/PARITY.md).
Results are in the reports of [Phase 0](docs/phase0/REPORT.md), [Phase 1](docs/phase1/REPORT.md),
[Phase 2](docs/phase2/REPORT.md), [Phase 3](docs/phase3/REPORT.md), [Phase 4](docs/phase4/REPORT.md), [Phase 5](docs/phase5/REPORT.md) and
[Phase 6](docs/phase6/REPORT.md).

## Read this first

- **Unofficial.** Not affiliated with, endorsed by or supported by Valve. Steam is a trademark of Valve Corporation.
- **It may conflict with the [Steam Subscriber Agreement](https://store.steampowered.com/subscriber_agreement/)**, which
  bars unauthorised software that controls Steam. Valve lists using an unauthorised client as grounds for restricting
  accounts. Using this could cost you access to your account.
- **Quit hushwisp before you play. Cloud saves have not been tested with it.** hushwisp also publishes its core as the
  running Steam, so a game started from its own shortcut may find our core instead of stock Steam and fail to start.
- **While hushwisp runs and is signed in, it holds back the updates that Steam starts by itself.** It stops a download
  that nobody asked for within about a second, if the installed Steam version allows that. Stopping a real download worked
  in every test; one that Steam's core started by itself has not come up yet. Your games may stay out of date until you
  open Steam. No setting of Steam is changed for it.
- It contains no Valve files. It loads the ones in your own Steam install, unmodified.
- It does not bypass, patch or emulate DRM, VAC or any anti-cheat, and does not modify games.

## Installing

The files are on the [release page](https://github.com/Coleismole/hushwisp/releases).

**Windows will warn you.** hushwisp is not signed with a certificate, because that costs money and a proof of identity.

- After a download with a browser, SmartScreen says "Windows protected your PC". It says so for every new version. The way
  on is "More info", then "Run anyway". Compare the file first: in PowerShell,
  `Get-FileHash .\hushwisp-<version>-setup.exe` must show the SHA-256 that stands in `SHA256SUMS` on the release page.
- hushwisp does not run on a PC while Smart App Control is on. The setup is blocked there, too.
- A virus scanner can report a new and rare program by mistake.

| Way | What to know |
|---|---|
| `hushwisp-<version>-setup.exe` | The usual way. It installs for you alone, into `%LOCALAPPDATA%\Programs\hushwisp`, and needs no admin rights |
| winget | Later, after the first releases. `winget upgrade` closes a running hushwisp without a question and brings it back in the tray. Its list of downloads is lost |
| `hushwisp-<version>-x64.zip` | For developers. Unpack it and start `hushwisp.exe`. Such a copy tells you about new versions, but does not replace itself, and cannot start with Windows |

You need 64-bit Windows 10 or 11 and an installed Steam. Steam's web pages also need the WebView2 Runtime.

## First start

**Nothing of Steam is loaded before you have read the risk and agreed.** The first page also asks whether hushwisp looks for
new versions, how much its notices show, and whether it starts with Windows. You can change all three later in the tab
Settings. Then you sign in once with a QR code; the sign-in of Steam itself is not taken over. There is nothing to import:
your library folders and games appear by themselves.

## Updates of hushwisp

- **hushwisp looks for a new version only if you choose that**, once a day, or when you click **Look now** in the tab About.
  It asks `github.com`, which then sees your IP address, the time, and "hushwisp" with its version. No id and nothing about
  your PC or Steam is sent.
- Nothing is installed without a click. hushwisp then loads the setup from GitHub, closes, and starts again. It refuses while
  a game runs, a save is on its way or a payment page is open. If the new version does not start, the old one is put back.
- **Every update is signed with a key of ours that is not on GitHub**, and hushwisp installs nothing else. That does not
  protect your first download: whoever has our GitHub account could put a bad setup there.
- You can check a signature yourself, with a tool that is part of Windows. Put our public key into a file `key.txt`, as one
  line: `hushwisp namespaces="hushwisp-update" ecdsa-sha2-nistp256 <key>`. Then, in `cmd`:
  `ssh-keygen -Y verify -f key.txt -I hushwisp -n hushwisp-update -s update.txt.sig < update.txt`. The text names the hash of
  the setup. **There is no key yet, so this version never looks for updates** and does not ask about them.

## Removing it

Use "Installed apps" in the Windows settings, or `winget uninstall`. Steam and your games stay as they are. Your hushwisp data
stay too, unless you tick "Also delete my hushwisp data". The device "hushwisp" stays in your Steam account until you remove it
there. The small setup program itself can stay in your temp folder until Windows cleans that up.

If you use the zip: sign out, quit, and delete its folder and `%LOCALAPPDATA%\hushwisp`.

## Downloads

- Nothing is installed, updated, verified or deleted without a click for exactly that game. hushwisp has its own list of
  downloads, one after the other, with pause, order and a speed limit that ends with the program. The list is not kept
  when hushwisp closes. What was downloaded stays on the disk, and Steam may finish it.
- **Uninstalling deletes the game's files.** Saves, mods and Workshop content in its folder can be lost. Steam also runs
  the game's own uninstall program, if it has one. hushwisp asks first and names the folder. It refuses if another app
  shares files with the game, because Steam could then remove that one too. It also refuses if it cannot tell from Steam's
  own lists which files belong to the game, because Steam would then delete the whole folder. It checks these lists for
  damage, but Steam reads them again later.
- **Verifying** downloads changed and missing files again, so mods can be lost.
- If you paused a game in Steam and click Update here, that pause is gone in Steam too.
- When Steam starts, hushwisp stops its download and gives way, as with everything else.

Left to Steam: starting games (see below), moving them, adding and removing library folders, licence agreements (one that is open must
be accepted in Steam), DLC and beta versions, rules for automatic updates, and removing a half-finished install.

## Starting games

This describes what is built. As said above, hushwisp's own start of games is switched off with the real core, and "Start in
Steam" is not.

- **hushwisp starts only games that are known to be played alone and that need nothing of Steam's own windows.** Games with
  anti-cheat software, games that can be played with others, and games of which it cannot tell are left to Steam. So are
  those that need a launcher, a setup step or a part of Steam that hushwisp does not have. The page of a game says why.
- There is no Steam overlay, no Steam controller layout and no pop-up for achievements.
- For a game with Steam Cloud switched on, it loads the cloud saves before a start and sends them after the game has ended.
  It never chooses between two saves: if they differ, it starts nothing and sends you to Steam.
- **If such a save could not be sent, or hushwisp cannot tell, a line on every tab says so** until it is sent or you say that
  Steam has it. Quit and Sign out ask first. Saves of games without Steam Cloud, or with it switched off, stay on this PC.
- "Start in Steam" closes hushwisp's connection, starts Steam and lets it start the game. Downloads here stop.
- Launch options are those of Steam. Once they can be changed here, a change counts there, too.

A right click on a game in the list, the menu key or Shift+F10 opens its menu. "Open folder" is there.

## Friends and chat

This describes what is built. As said above, announcing a state and writing are switched off with the real core. While hushwisp
announces nothing, Steam does not tell it the state of your friends, and the list says "State not known".

- **hushwisp shows nothing about you until you choose a state in the tab Friends**: Online, Invisible or Offline. From then
  on it announces that state each time it signs in, until you change it. Online turns to away after 5 minutes without
  keyboard or mouse, and to away for a long time after 2 hours. The tab always says what was announced. Signing out, or
  signing in with another account, forgets the choice.
- Messages go through Valve's core, as in Steam. hushwisp does not keep them: no text, name or id of a friend is in a log or
  a file of ours. We do not know what Valve keeps.
- A message is sent once, when you press Enter or Send. If Steam does not answer, hushwisp says that the message may have
  arrived, and never sends it again by itself.
- Notices show no name unless you choose that. The text of a message is never in a notice.
- Chat makes hushwisp more visible to Valve than reading a library does. See the risk to your account above.

Left to Valve's web chat: groups, voice, pictures and stickers. Left to Steam's web pages: adding and removing friends.

## Steam's web pages

Store, community, market, workshop, support and Valve's web chat open in a window of their own, `hushwisp-web.exe`. It uses
the [WebView2 Runtime](https://learn.microsoft.com/en-us/microsoft-edge/webview2/) of Microsoft, which is part of Windows
11. hushwisp never installs it.

- **You sign in there separately**, with your phone. These pages never get the sign-in of hushwisp.
- **Nothing stays by default.** Closing the window deletes its cookies and files. That does not end the session at Valve
  before it expires, and special tools can recover deleted files. With "Stay signed in on these pages" the folder stays
  until you switch that off or sign out of hushwisp. It is then as safe as in a browser: malware that runs as you can take it.
- The top line shows the host of the page. The window opens only `store.`, `checkout.`, `login.` and
  `help.steampowered.com` and `steamcommunity.com`. For other addresses it offers your browser. **During a payment it lets
  every https host through**, because the pages of payment providers and banks are elsewhere. Read the host in that line
  before you type anything.
- If Steam starts during a payment, hushwisp gives way and that window closes. Look into your Steam account to see whether
  the purchase went through.
- Pages can load parts from other companies, as in any browser. Microsoft's SmartScreen stays on and can send addresses to
  Microsoft, and the runtime updates itself and reports to Microsoft as your Windows is set up.
- Links to Steam itself never start Steam or a game. Some open the matching page here: an install link opens hushwisp's
  own page of that game. Downloads are refused.
- Pages may look for a running Steam on your PC. hushwisp stops such requests, but **not those by WebSocket**: our test
  showed that they get through. A bare connection without any content can also still happen. A page can therefore notice
  a running Steam, as in every browser.

## Your data

**Kept on your PC**, in `%LOCALAPPDATA%\hushwisp`:

| File | Content | Deleted |
|---|---|---|
| `session.bin` | SteamID, account name and the token that keeps you signed in, encrypted by Windows for your user. Never your password | When you sign out, when it has expired, when Steam says that it was revoked, or when the file is damaged. After any other refusal it stays until you sign out |
| `risk.bin` | One byte, only while a step runs that could crash the program, such as an order to install or delete a game, or while `session.bin` should be gone but could not be deleted | After that |
| `play.bin` | App numbers only: games whose last save may be only on this PC, and games that you always start in Steam. `play.tmp` and `play.bad` are the same list while it is written, or after it was damaged | An entry goes when its save is in the cloud, or when you say that Steam has it. The list stays when you sign out |
| `settings.bin` | Your state for friends, how much a notice shows, whether web pages stay signed in, whether you have agreed on the first page, and whether hushwisp looks for new versions. No account and no id | Never. Signing out resets the first and the third |
| `update.bin` | When hushwisp last looked for a new version, the newest one it has seen, and those that you skipped or that did not start | Never |
| `update` | The setup of a new version while it is loaded and installed | After that |
| `web` | Cookies and pages of the web window | When you close it. After a crash, at the next start |
| `web-kept` | The same, only if you chose to stay signed in there | When you switch that off, sign out, or sign in with another account |
| `covers` | Pictures of the games that you scrolled past, at most 128 MB | When you sign out, or when a new sign-in succeeds |
| `logs` | Events and error numbers. No names, ids, games or addresses | The oldest part, above 1 MB per program |

The encryption protects the file from other users and on a stolen disk. It does not protect against malware that runs
as you. Valve's core keeps its own files in the Steam folder, as with stock Steam. It also keeps a copy of the
sign-in there. In our test, stock Steam then used the sign-in made for hushwisp in place of its own.

**Also on your PC**, if you use the setup: the program folder, a Start menu entry, an entry in "Installed apps", and, if you
choose it, one for the start with Windows. All of them go when you remove hushwisp.

**Sent by hushwisp itself**, without the web window, only over HTTPS:

- `api.steampowered.com`: requests to sign in, and only after you press a button. They hold the device name "hushwisp" and,
  if you sign in by password, your account name, the password encrypted with a key from Valve, and the Steam Guard code.
  The name of your PC is not sent.
- `shared.steamstatic.com`: requests for cover pictures. Their addresses hold the ids of the games that you scroll past.
- `avatars.steamstatic.com`: requests for the pictures of the friends that you scroll past. They stay in memory only.
- `github.com` and its servers for files: requests for a new version, only as described above.

Valve's core also has its own connection to Steam, as always. It downloads games, and it carries your state and your
messages. The web window talks to the hosts of the pages that you open there. There is no telemetry and no server of ours.

**Signing out** deletes hushwisp's own copy of the sign-in. It does not remove the device "hushwisp" from your
account, and Steam on this PC may still use the same sign-in. If you remove the device in Steam Guard, Steam may ask you to
sign in again.

## What is here

| Path | Purpose |
|---|---|
| `crates/host` | `hushwisp.exe`: tray icon and the thread that owns the core. Always running |
| `crates/ui` | `hushwisp-ui.exe`: the window. A separate process that ends when you close it |
| `crates/web` | `hushwisp-web.exe`: Steam's web pages. A separate process that the host starts, and ends with all its helpers |
| `crates/core` | Finds, checks and hosts the Steam core, and the mock core |
| `crates/auth` | Sign-in and the encrypted file. Only the host can reach it |
| `crates/net` | HTTPS to the fixed addresses above |
| `crates/setup` | `hushwisp-setup.exe`: installs, updates, repairs and removes hushwisp |
| `crates/update` | Checks the signed text about a new version |
| `crates/ipc`, `crates/log` | Messages between the three programs, and a log that cannot hold private data |
| `crates/bench` | `hushwisp-bench.exe`: measures the programs and fails above the limits. Not shipped |
| `tools/check-repo.ps1` | Fails on binaries, account data, launch buttons, wrong licences and wrong crate dependencies |
| `tools/package.ps1`, `tools/sign.ps1` | Make the zip and the content of the setup, and sign the programs once there is a certificate |
| `tools/release-text.ps1`, `tools/release-sign.ps1` | Write and sign the text about a release. The second one is for the owner only |
| `tools/install-test.ps1` | Installs for real. Runs only on a throwaway machine of GitHub |
| `packaging/winget` | Templates for winget |
| `tools/measure.ps1`, `tools/disk.ps1` | Read-only RAM, CPU and disk measurement |
| `spike/corespike` | Phase 0 test program that hosts Valve's core. Not product code |
| `spike/ui` | The same list window in three UI toolkits, for memory comparison |
| `docs` | Specification, reports and raw data |

Do not run `corespike host` unless you accept the account risk. It refuses to start while Steam is running.

## Build and test

You need 64-bit Windows 10 or 11, [rustup](https://rustup.rs), and the Visual Studio C++ build tools with a Windows SDK.
The Rust version is pinned in `rust-toolchain.toml`.

```powershell
cargo build --locked --workspace
cargo test --locked --workspace
powershell -ExecutionPolicy Bypass -File tools\check-repo.ps1
```

Build before you test: the tests of the host need `hushwisp-ui.exe` and `hushwisp-web.exe` beside `hushwisp.exe`.
The tests only use the mock core and are safe while Steam runs. They contact nobody, except for what Microsoft's runtime
does by itself: one test opens a page that is built in with the real WebView2.

A setup to try out needs the files of a zip:

```powershell
cargo build --release --locked -p hushwisp -p hushwisp-ui -p hushwisp-web -p hushwisp-setup
powershell -ExecutionPolicy Bypass -File tools\package.ps1 -BinDir target\release -OutDir target\dist
Expand-Archive -Force target\dist\hushwisp-0.2.0-x64.zip target\payload
$env:HUSHWISP_PAYLOAD = "$PWD\target\payload"; cargo build --release --locked -p hushwisp-setup
Remove-Item Env:HUSHWISP_PAYLOAD   # the setup inside the zip must have no payload
target\release\hushwisp-setup.exe --mock=dev   # into the folder of a mock, not for real
```

The cargo feature `attended` adds measurements for tests with a real account. Never build a package with it.

## The mock core

**`hushwisp.exe` without `--mock` loads Valve's core if Steam is installed.** For everyday work, use the mock:

```powershell
target\debug\hushwisp.exe --mock=id=dev
target\debug\hushwisp.exe --mock=id=dev --quit
```

The mock is a stand-in inside the same program. It behaves like the core towards the rest of hushwisp, but it loads no
Valve file, touches no Steam registry key and ignores a running Steam. It never
writes or deletes a game file. The window says `TEST MODE`. Each `id` has its
own window, log folder and registry key (`HKCU\Software\hushwisp-mock\<id>`), so several can run side by side.

More settings follow after a comma:

```powershell
target\debug\hushwisp.exe --mock=id=dev,signed_in=1,apps=2000   # signed in, with made-up games
target\debug\hushwisp.exe --mock=id=dev,signin=email             # a sign-in that asks for a code
target\debug\hushwisp.exe --mock=id=dev,games=1                  # pretends that a game runs
target\debug\hushwisp.exe --mock=id=dev,signed_in=1,apps=50,dl_mbps=40   # slow downloads, to look at them
```

For downloads:

| Setting | Default | Effect |
|---|---|---|
| `reach` | `change` | What this Steam version seems to allow: `none`, `hold` (only stopping downloads) or `change` |
| `size_mb` | 100 | Size of every download |
| `dl_mbps` | 800 | Speed in Mbit/s |
| `dl_fail` | `none` | How a download fails: `disk`, `net`, `locked`, `silent` (nothing happens) or `error` |
| `foreign` | 0 | How many times the core starts another download by itself |
| `stop_ms` | 100 | Time until a stopped download is quiet |
| `uninstall_ms` | 200 | Time that uninstalling takes |
| `job` | 0 | 1: updates one made-up game at once, for the benchmark |

For friends, chat and web pages:

| Setting | Default | Effect |
|---|---|---|
| `social` | `full` | What this Steam version seems to allow: `none`, `read` (only the list), `link` (reading, but no sending and no state) or `full` |
| `friends` | 0 | Number of made-up friends, up to 2,500 |
| `friend_churn` | 0 | How many friends change their state per second |
| `chat` | `ok` | What becomes of a message: `ok`, `limited`, `not-friend`, `fail`, `silent` (no answer) or `changed` (the server returns another text) |
| `chat_every_ms` | 0 | The first friend writes this often |
| `offline_msgs` | 0 | Unread messages at the start |
| `link` | `ok` | The connection for messages: `ok`, `fail` or `gap` (every third message is lost) |
| `presence` | `unset` | The state that seems to be chosen: `unset`, `online`, `invisible` or `offline` |
| `web` | `window` | The web window of a mock never opens a page of Steam. `window`: it is empty. `selftest`: it shows a page that is built in, with the real WebView2 |

For the first page and updates of hushwisp:

| Setting | Default | Effect |
|---|---|---|
| `welcome` | 0 | 1: shows the first page until it is accepted |
| `update` | none | A folder with `update.txt`, its signature and a setup, in place of GitHub |
| `update_key` | none | The public key for it, 128 hex digits |
| `update_ms` | 0 | Pause before each part of the loading |
| `update_after_ms` | 600000 | Time until the first look |

A mock never uses the network. Its sign-in, covers and logs are in `%LOCALAPPDATA%\hushwisp\mock-<id>`. All settings are in
section 6.6 of the Phase 1 specification, section 10.1 of Phase 2, section 10 of Phase 3, section 11 of Phase 4 and
section 12.1 of Phase 6.

## Benchmark

```powershell
cargo build --release --locked -p hushwisp -p hushwisp-ui -p hushwisp-web -p hushwisp-setup -p hushwisp-bench
target\release\hushwisp-bench.exe run --dir target\release --core mock
```

This takes about 27 minutes and measures memory, CPU and wakeups with the window never opened, open, and closed again:
first signed out, then signed in with 2,000 made-up games and their covers. Then it measures a pretended download without
a window and with the Downloads tab open, and the time after a download. At last come 300 made-up friends, a chat, a
web window that is opened and closed ten times, also with the real WebView2, and the time after a look for an update.
`--signed-in` measures only the library, the downloads and the update, `--friends` only friends, chat and the web window.
Leave the window alone that opens meanwhile. CI runs it for every change. **Numbers with the mock core are only our own
overhead**, not those of the product with Valve's core loaded.

Two commands load Valve's core. They need Steam closed first and carry the account risk described above. They end
with exit code 2 if you have not agreed on the first page of hushwisp yet:

- `run --core real` measures signed out, in about 13 minutes. With `--signed-in` it measures the saved sign-in instead.
  It stops if the core is not in the state that was asked for, or if hushwisp itself is downloading. It never starts a download.
  It also never shows you to your friends, whatever you have chosen. Only `--announced` does, and it stops if you have not
  chosen a state.
- `window-effect` compares the core with a window open, minimised, closed, of another program, and with a slower timer.
  It takes about 12 minutes.

## Licence

The code of hushwisp is under the [MIT licence](LICENSE). That covers neither the name Steam nor anything of Valve. The parts
that others have written keep their own licences. `THIRD-PARTY.txt` in every package lists them, among them
[Slint](https://slint.dev), which hushwisp uses under its royalty-free licence.
