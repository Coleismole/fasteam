# fasteam

An experiment: a lightweight desktop client for Steam on Windows, written in Rust, without an embedded browser.

**Status: Phase 1, a skeleton for developers. There is no usable app yet:** no sign-in, no library, no downloads and
no launching. It has a tray icon, a small window, and keeps Valve's core loaded, signed out. There are no releases,
and the builds are not meant for users.
What it should do is in [docs/phase1/SPEC.md](docs/phase1/SPEC.md). The feasibility results are in
[docs/phase0/REPORT.md](docs/phase0/REPORT.md).

## Read this first

- **Unofficial.** Not affiliated with, endorsed by or supported by Valve. Steam is a trademark of Valve Corporation.
- **It may conflict with the [Steam Subscriber Agreement](https://store.steampowered.com/subscriber_agreement/)**, which
  bars unauthorised software that controls Steam. Valve lists using an unauthorised client as grounds for restricting
  accounts. Using this could cost you access to your account.
- **Games may fail to start while it runs.** fasteam publishes its core as the running Steam. A Steam game started from
  its own shortcut may find our signed-out core instead of stock Steam and fail to start. Quit fasteam before you play.
- It contains no Valve files. It loads the ones in your own Steam install, unmodified.
- It does not bypass, patch or emulate DRM, VAC or any anti-cheat, and does not modify games.

## What is here

| Path | Purpose |
|---|---|
| `crates/host` | `fasteam.exe`: tray icon and the thread that owns the core. Always running |
| `crates/ui` | `fasteam-ui.exe`: the window. A separate process that ends when you close it |
| `crates/core` | Finds, checks and hosts the Steam core, and the mock core |
| `crates/ipc`, `crates/log` | Messages between the two programs, and a log that cannot hold private data |
| `crates/bench` | `fasteam-bench.exe`: measures the programs and fails above the limits. Not shipped |
| `tools/check-repo.ps1` | Fails on binaries, account data, wrong licences and wrong crate dependencies |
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
The tests only use the mock core and are safe while Steam runs.

## The mock core

**`fasteam.exe` without `--mock` loads Valve's core if Steam is installed.** For everyday work, use the mock:

```powershell
target\debug\fasteam.exe --mock=id=dev
target\debug\fasteam.exe --mock=id=dev --quit
```

The mock is a stand-in inside the same program. It behaves like the core towards the rest of fasteam, but it loads no
Valve file, touches no Steam registry key and ignores a running Steam. The window says `TEST MODE`. Each `id` has its
own window, log folder and registry key (`HKCU\Software\fasteam-mock\<id>`), so several can run side by side.

More settings follow after a comma, for example `--mock=id=dev,games=1` to pretend that a game runs. The full list is in
section 6.6 of the specification.

## Benchmark

```powershell
cargo build --release --locked -p fasteam -p fasteam-ui -p fasteam-bench
target\release\fasteam-bench.exe run --dir target\release --core mock
```

This takes about four minutes and measures memory, CPU and wakeups with the window never opened, open, and closed again.
CI runs it for every change. **Numbers with the mock core are only our own overhead**, not those of the product with
Valve's core loaded.

`--core real` measures with Valve's core. It takes about 13 minutes, needs Steam closed first, and carries the account
risk described above.
