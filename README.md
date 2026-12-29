# fasteam

An experiment: a lightweight desktop client for Steam on Windows, written in Rust, without an embedded browser.

**Status: Phase 0, feasibility only. There is no usable app yet.** Results: [docs/phase0/REPORT.md](docs/phase0/REPORT.md).

## Read this first

- **Unofficial.** Not affiliated with, endorsed by or supported by Valve. Steam is a trademark of Valve Corporation.
- **It may conflict with the [Steam Subscriber Agreement](https://store.steampowered.com/subscriber_agreement/)**, which
  bars unauthorised software that controls Steam. Valve lists using an unauthorised client as grounds for restricting
  accounts. Using this could cost you access to your account.
- It contains no Valve files. It loads the ones in your own Steam install, unmodified.
- It does not bypass, patch or emulate DRM, VAC or any anti-cheat, and does not modify games.

## What is here

| Path | Purpose |
|---|---|
| `spike/corespike` | Test program that hosts Valve's core. Not product code |
| `spike/ui` | The same list window in three UI toolkits, for memory comparison |
| `tools/measure.ps1`, `tools/disk.ps1` | Read-only RAM, CPU and disk measurement |
| `docs/phase0` | Report and raw data |

Do not run `corespike host` unless you accept the account risk. It refuses to start while Steam is running.
