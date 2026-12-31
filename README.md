# fasteam

An experiment: a lightweight desktop client for Steam on Windows, written in Rust, without an embedded browser.

**Status: Phase 3, for developers.** It has a tray icon that keeps Valve's core loaded, and a window with sign-in and a
list of your games and of the others that are installed on the PC. Sign-in by QR code, the library and the hand-over to
stock Steam are tested with a real account. Not tested with one: signing in by password, which is therefore hidden,
signing out and in again, and a lost internet connection. There are no releases, and the builds are not meant for users.

**Installing, updating, verifying and uninstalling work, but are new.** With the real core they were tested with one small
test app of Valve, not with a large game. They work only with Steam versions that fasteam knows. fasteam cannot start games.

What it should do is in the specifications of [Phase 1](docs/phase1/SPEC.md), [Phase 2](docs/phase2/SPEC.md) and
[Phase 3](docs/phase3/SPEC.md).
Results are in the reports of [Phase 0](docs/phase0/REPORT.md), [Phase 1](docs/phase1/REPORT.md),
[Phase 2](docs/phase2/REPORT.md) and [Phase 3](docs/phase3/REPORT.md).

## Read this first

- **Unofficial.** Not affiliated with, endorsed by or supported by Valve. Steam is a trademark of Valve Corporation.
- **It may conflict with the [Steam Subscriber Agreement](https://store.steampowered.com/subscriber_agreement/)**, which
  bars unauthorised software that controls Steam. Valve lists using an unauthorised client as grounds for restricting
  accounts. Using this could cost you access to your account.
- **Quit fasteam before you play. Cloud saves have not been tested with it.** fasteam also publishes its core as the
  running Steam, so a game started from its own shortcut may find our core instead of stock Steam and fail to start.
- **While fasteam runs and is signed in, it holds back the updates that Steam starts by itself.** It stops a download
  that nobody asked for within about a second, if the installed Steam version allows that. Stopping a real download worked
  in every test; one that Steam's core started by itself has not come up yet. Your games may stay out of date until you
  open Steam. No setting of Steam is changed for it.
- It contains no Valve files. It loads the ones in your own Steam install, unmodified.
- It does not bypass, patch or emulate DRM, VAC or any anti-cheat, and does not modify games.

## Downloads

- Nothing is installed, updated, verified or deleted without a click for exactly that game. fasteam has its own list of
  downloads, one after the other, with pause, order and a speed limit that ends with the program. The list is not kept
  when fasteam closes. What was downloaded stays on the disk, and Steam may finish it.
- **Uninstalling deletes the game's files.** Saves, mods and Workshop content in its folder can be lost. Steam also runs
  the game's own uninstall program, if it has one. fasteam asks first and names the folder. It refuses if another app
  shares files with the game, because Steam could then remove that one too. It also refuses if it cannot tell from Steam's
  own lists which files belong to the game, because Steam would then delete the whole folder. It checks these lists for
  damage, but Steam reads them again later.
- **Verifying** downloads changed and missing files again, so mods can be lost.
- If you paused a game in Steam and click Update here, that pause is gone in Steam too.
- When Steam starts, fasteam stops its download and gives way, as with everything else.

Left to Steam: starting and moving games, adding and removing library folders, licence agreements (a game that has one must
be installed in Steam once), DLC and beta versions, rules for automatic updates, and removing a half-finished install.

## Your data

**Kept on your PC**, in `%LOCALAPPDATA%\fasteam`:

| File | Content | Deleted |
|---|---|---|
| `session.bin` | SteamID, account name and the token that keeps you signed in, encrypted by Windows for your user. Never your password | When you sign out, when it has expired, when Steam says that it was revoked, or when the file is damaged. After any other refusal it stays until you sign out |
| `risk.bin` | One byte, only while a step runs that could crash the program, such as an order to install or delete a game, or while `session.bin` should be gone but could not be deleted | After that |
| `covers` | Pictures of the games that you scrolled past, at most 128 MB | When you sign out, or when a new sign-in succeeds |
| `logs` | Events and error numbers. No names, ids, games or addresses | The oldest part, above 1 MB per program |

The encryption protects the file from other users and on a stolen disk. It does not protect against malware that runs
as you. Valve's core keeps its own files in the Steam folder, as with stock Steam. It also keeps a copy of the
sign-in there. In our test, stock Steam then used the sign-in made for fasteam in place of its own.

**Sent by fasteam**, only over HTTPS and only to Valve:

- `api.steampowered.com`: requests to sign in, and only after you press a button. They hold the device name "fasteam" and,
  if you sign in by password, your account name, the password encrypted with a key from Valve, and the Steam Guard code.
  The name of your PC is not sent.
- `shared.steamstatic.com`: requests for cover pictures. Their addresses hold the ids of the games that you scroll past.

Valve's core also has its own connection to Steam, as always, and it is the one that downloads games. There is no telemetry and no server of ours.

**Signing out** deletes fasteam's own copy of the sign-in. It does not remove the device "fasteam" from your
account, and Steam on this PC may still use the same sign-in. If you remove the device in Steam Guard, Steam may ask you to
sign in again.

## What is here

| Path | Purpose |
|---|---|
| `crates/host` | `fasteam.exe`: tray icon and the thread that owns the core. Always running |
| `crates/ui` | `fasteam-ui.exe`: the window. A separate process that ends when you close it |
| `crates/core` | Finds, checks and hosts the Steam core, and the mock core |
| `crates/auth` | Sign-in and the encrypted file. Only the host can reach it |
| `crates/net` | HTTPS to the two fixed addresses above |
| `crates/ipc`, `crates/log` | Messages between the two programs, and a log that cannot hold private data |
| `crates/bench` | `fasteam-bench.exe`: measures the programs and fails above the limits. Not shipped |
| `tools/check-repo.ps1` | Fails on binaries, account data, launch buttons, wrong licences and wrong crate dependencies |
| `tools/package.ps1`, `tools/sign.ps1` | Make the zip, and sign the programs once there is a certificate |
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

Build before you test: the tests of the host need `fasteam-ui.exe` beside `fasteam.exe`.
The tests only use the mock core, contact nobody and are safe while Steam runs.

The cargo feature `attended` adds measurements for tests with a real account. Never build a package with it.

## The mock core

**`fasteam.exe` without `--mock` loads Valve's core if Steam is installed.** For everyday work, use the mock:

```powershell
target\debug\fasteam.exe --mock=id=dev
target\debug\fasteam.exe --mock=id=dev --quit
```

The mock is a stand-in inside the same program. It behaves like the core towards the rest of fasteam, but it loads no
Valve file, touches no Steam registry key and ignores a running Steam. It never
writes or deletes a game file. The window says `TEST MODE`. Each `id` has its
own window, log folder and registry key (`HKCU\Software\fasteam-mock\<id>`), so several can run side by side.

More settings follow after a comma:

```powershell
target\debug\fasteam.exe --mock=id=dev,signed_in=1,apps=2000   # signed in, with made-up games
target\debug\fasteam.exe --mock=id=dev,signin=email             # a sign-in that asks for a code
target\debug\fasteam.exe --mock=id=dev,games=1                  # pretends that a game runs
target\debug\fasteam.exe --mock=id=dev,signed_in=1,apps=50,dl_mbps=40   # slow downloads, to look at them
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

A mock never uses the network. Its sign-in, covers and logs are in `%LOCALAPPDATA%\fasteam\mock-<id>`. All settings are in
section 6.6 of the Phase 1 specification, section 10.1 of Phase 2 and section 10 of Phase 3.

## Benchmark

```powershell
cargo build --release --locked -p fasteam -p fasteam-ui -p fasteam-bench
target\release\fasteam-bench.exe run --dir target\release --core mock
```

This takes about 15 minutes and measures memory, CPU and wakeups with the window never opened, open, and closed again:
first signed out, then signed in with 2,000 made-up games and their covers. Then it measures a pretended download without
a window and with the Downloads tab open, and the time after a download. `--signed-in` leaves out the first part.
Leave the window alone that opens meanwhile. CI runs it for every change. **Numbers with the mock core are only our own
overhead**, not those of the product with Valve's core loaded.

Two commands load Valve's core. They need Steam closed first and carry the account risk described above:

- `run --core real` measures signed out, in about 13 minutes. With `--signed-in` it measures the saved sign-in instead.
  It stops if the core is not in the state that was asked for, or if fasteam itself is downloading. It never starts a download.
- `window-effect` compares the core with a window open, minimised, closed, of another program, and with a slower timer.
  It takes about 12 minutes.
