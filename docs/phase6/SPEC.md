# hushwisp Phase 6 spec: installer, updates, winget, first run

Status: draft, attacked once by a second reviewer; what he changed is in section 20. File: `docs/phase6/SPEC.md`. It extends the specs of [Phase 1](../phase1/SPEC.md), [Phase 2](../phase2/SPEC.md), [Phase 3](../phase3/SPEC.md) and [Phase 4](../phase4/SPEC.md); anything not mentioned here stays. "Must" is testable. There is no Phase 5 spec yet; its parity list also names "start with Windows" and a settings page. Whichever phase comes first builds them, with the rules of section 9. Where Phase 5 changes a file format or a number used here, take the next free one.

Marks: **[S-n]** public source n in section 17. **[M]** measured on 2026-12-30: a throwaway test in `scratch`, a file size, or the headers of a public GitHub download. **[R]** read in this repo. **[G]** guess. **[I-n]**, **[W-n]**: depends on that test in section 13. Everything else is a design choice. Nothing of this phase has been built.

## 1. Scope

**In:** one setup program per user, without admin rights; uninstall; Start menu entry; start with Windows as an option; updates found by hushwisp and installed after a click; our own signature on updates; release workflow; winget manifest; first run; README for users.

**Out, and why**

| Left out | Reason |
|---|---|
| Installing updates without a click | It closes the core, and it would give whoever holds the key every PC at once. Parity phase, only after several good releases |
| Installing for all users, a service, a scheduled task | Need admin rights or run all the time |
| ARM64, 32-bit | The core we load is the 64-bit one |
| Delta updates | The whole setup is about 13 MB |
| Installing Steam or WebView2 | We point to the page of the maker. hushwisp downloads only itself |
| Choosing the folder, desktop icon | One fixed place makes update and uninstall simple. Windows can pin the program |
| Toasts with buttons | The app id of this phase is the basis for them. Parity phase |
| Launching | Not part of this phase. Phase 5 decides about it |

**Rules that decide every doubt**
1. Setup, update and uninstall never read, write or delete anything of Steam: no file, no `Software\Valve` key, no process. The one existing exception is the host's own repair of its stale entry (6.4).
2. Nothing is asked of GitHub before the user has allowed it or clicked. No update is installed without a click.
3. A program that did not come with a good signature of ours is never started by the updater. If a check cannot be made, the answer is no.
4. At every moment, also after a power cut, `hushwisp.exe` exists and starts, or puts itself right. The limits of that are in section 16.
5. A failed update leaves the old version running and says so.
6. The secret key exists only with the owner. Not in the repo, CI, a secret of GitHub, a chat, or a command that an agent runs.
7. We never tell a user to switch off a protection of Windows.
8. Setup, update and uninstall do nothing with admin rights that they could do without (5.7). hushwisp runs in a folder that the user can write to, so an elevated program must never start anything from there.

**Live-run rule of Phase 1 stays.** Builders use the mock only, and no builder installs anything on a real PC. Real installs run on the throwaway machines of GitHub (12.3).

## 2. Decisions

### 2.1 Form of the installer

| Form | Own size | Licence, cost | Without a certificate | For us |
|---|---|---|---|---|
| **Own Rust program** | about 0.4 MB [G] | ours | SmartScreen warning | **chosen** |
| Inno Setup 7 | about 2 MB [S-9] | own free licence, commercial use allowed [S-10]; its site asks commercial users to buy one [S-9] | the same | second choice. Mature, per user |
| NSIS 3 | 34 KB [S-11] | free for any use [S-11] | the same. Its stub is also popular with malware, so more false alarms [G] | no |
| WiX (MSI) | small | MS-RL; the ready-made program costs a fee for users with revenue of 10,000 USD or more [S-12] | the same | no. Made for admins; logic of our own is awkward |
| MSIX | small | free | **cannot be used:** unsigned packages with programs need PowerShell as admin, Windows 11, and are not meant for distribution [S-8] | no. It would also redirect files and registry |

*Why our own:* the hard part is not copying files. It is closing a running core in the right order, replacing four programs so that a power cut does no harm, going back, and testing all of it without a real PC. That code is needed for updates in any case. With Inno Setup it would exist twice, once in Pascal script. **If the setup is not finished and reviewed in time, Inno Setup replaces section 5 only**; sections 4 and 6 to 9 stay.

- **Payload:** the finished programs are built into the setup as they are, without compression. Today they are 11.4 MB together with the texts, the web program adds about 1 MB [M, G]. So the setup has about 13 MB, half of the limit. *Why not smaller:* it needs no code, and a packed program looks more like malware to scanners [G]. If the setup passes 20 MB, use Windows' own Compression API; still no crate.
- **The zip stays**, for developers. A copy that was unpacked and not installed is told about new versions, but does not replace itself (7.6).

### 2.2 What the user sees without a certificate

| Protection | What happens | What we say |
|---|---|---|
| SmartScreen, after a download with a browser | "Windows protected your PC". The user has to choose "Run anyway"; a company can forbid that [S-1]. **Every new version starts from zero**, because an unsigned file cannot inherit trust [S-1] | README and release page describe the window, and how to compare the SHA-256 first |
| Smart App Control, on some Windows 11 PCs | unknown unsigned programs are blocked [S-2]. It looks at every program, not only at downloads [S-1]. We know of no way to allow a single one [G] | "hushwisp does not run on this PC while Smart App Control is on." No advice to switch it off. The setup itself is blocked too, so this text can only stand in the README; an installed copy sees it only if the protection comes on later |
| Scanners | false alarms are likely for a new program that loads a foreign DLL [G] | the report form of Microsoft [S-3] is a task of the owner |

- An update that hushwisp loads itself has no mark of the web, so SmartScreen does not ask [G, W-3]. We neither set nor remove that mark. Our own signature is the check there.
- **A certificate helps, but is not needed.** An EV certificate no longer avoids the warning [S-1]. Microsoft's Artifact Signing begins at 9.99 USD a month and needs proof of identity [S-1]. SignPath signs open source projects for free, but wants an OSI licence for every part and no proprietary ones [S-13]. We use Slint under its royalty-free licence, which is not one of those, so it probably does not fit [G]. `sign.ps1` stays the place where a certificate would go in. The names of the files do not change with it.

### 2.3 Signature of our own: ECDSA P-256 in the format of `ssh-keygen`

*Why not Ed25519:* Windows' own functions have no documented Ed25519 signatures. Their Curve25519 entry cites the paper on key exchange [S-4]. It would need a new crate in the one place where a mistake costs most. ECDSA with P-256 is in every Windows 10 and 11 [S-4, S-5].

*Why `ssh-keygen`:* it is part of the owner's Windows [M]. It keeps the key in one file with a passphrase and signs any file (`-Y sign`). Nobody has to write a program that handles the secret key. Anybody can check our files with the same tool.

**Tried [M]:** a key and a signature made by the `ssh-keygen.exe` of Windows were accepted by Windows' own crypto functions after taking the format apart by hand; one changed bit was refused.

No new third-party crate. New are only the use of `windows` 0.62.2, already in `Cargo.lock` (MIT or Apache-2.0), in the setup, and more `windows-sys` features.

## 3. Files and owners

Edit only your own files. Ask the owner for a contract change. The first commits of owner 2 may add empty match arms in the other crates.

| Owner | Files |
|---|---|
| **1 setup and verifying** | `crates/setup/**` (new), `crates/update/**` (new) |
| **2 host and shared** | `crates/host/**`, `crates/ipc/**`, `crates/log/**`, `crates/net/**`, `crates/core/**` (only mock keys), `Cargo.toml`, `Cargo.lock` |
| **3 window, release, bench** | `crates/ui/**`, `crates/web/**` (only the app id and `--version`), `crates/bench/**`, `.github/**`, `tools/**`, `packaging/winget/**`, `README.md` |
| **lead** | `docs/**`, `LICENSE` once the owner has chosen, the tests with the owner |

| New file | Content |
|---|---|
| `ipc/src/brand.rs` | the only place for product name, publisher, app id, folder names and repo address |
| `update/src/{text,sshsig,verify,keys}.rs` | section 4. `text.rs` and `sshsig.rs` are pure; `verify.rs` calls `bcrypt.dll` |
| `setup/src/{main,args,dialog,place,files,journal,shell}.rs`, `build.rs`, `app.rc`, `app.manifest` | section 5. `journal.rs` decides without touching the disk and is table-tested |
| `host/src/update.rs`, `host/src/settings.rs` (extended) | section 7 |
| `ui/src/welcome.rs`, `ui/src/update.rs`, `ui/src/ui/{welcome,update}.slint` | sections 8 and 9 |
| `.github/workflows/release.yml` | section 11 |
| `tools/release-text.ps1`, `tools/release-sign.ps1`, `tools/install-test.ps1` | sections 4.4, 11, 12.3 |

| Crate | Dependencies |
|---|---|
| `hushwisp-update` (library) | `windows-sys` (`Win32_Security_Cryptography`) |
| `hushwisp-setup` (`hushwisp-setup.exe`) | ipc, log; `windows` 0.62.2 for shortcuts (COM), `windows-sys`; build: `embed-resource` |
| `hushwisp` | adds `hushwisp-update` |

**Borders**, enforced by `check-repo.ps1`: the setup must not reach core, auth, net, update, `slint` or `webview2-com`. Window and web program must not reach `hushwisp-update`. The name of a `Software\Valve` key may not appear in `crates/setup`.

**Names, fixed at the first release.** They end up on the PCs of users and in the updater. Changing them later means a migration. **So the owner's choice of a name must come before the first public release**, not before building.

| Part | Value today |
|---|---|
| Programs | `%LOCALAPPDATA%\Programs\hushwisp` |
| Data, as before | `%LOCALAPPDATA%\hushwisp` |
| Entry in "Installed apps" | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\hushwisp` |
| Start with Windows | value `hushwisp` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |
| Start menu | `hushwisp.lnk` in the user's Programs folder |
| App id | `Coleismole.Hushwisp` |
| Address | `https://github.com/Coleismole/hushwisp/releases/` |

## 4. `hushwisp-update`: the signed text (owner 1)

### 4.1 `update.txt`
ASCII, lines end with LF, at most 1 KiB, exactly these eight lines in this order, nothing else:

```
hushwisp-update 1
version 0.6.0
date 2027-02-01
commit <40 hex digits>
file hushwisp-0.6.0-setup.exe
size 13631488
sha256 <64 hex digits>
end
```

- `version`: three numbers from 0 to 65535 without leading zeros. `file` must be exactly the name that follows from the version. `size` is between 1 and 25 MiB. Hex is lower case. A missing, doubled, unknown or reordered line refuses the whole text.
- `date` is only shown. It decides nothing, as the clock of a PC can be wrong.

### 4.2 `update.txt.sig`
The armored output of `ssh-keygen -Y sign -n hushwisp-update`, at most 2 KiB. Accepted only if all of this is so: magic `SSHSIG`, version 1, namespace `hushwisp-update`, reserved field empty, hash `sha512`, key type and signature type `ecdsa-sha2-nistp256`, no bytes left over at any level, r and s positive and at most 32 bytes. *Why the namespace:* a signature that the same key made for something else is worth nothing here.

The key inside the file is only used to pick one of ours; one that is not built in is refused. The signature covers `SSHSIG`, namespace, reserved, hash name and the SHA-512 of the text; that is hashed with SHA-256 and given to `BCryptVerifySignature` with the built-in key.

### 4.3 API
```rust
pub struct Version(pub u16, pub u16, pub u16);
pub struct Offer { pub version: Version, pub date: [u8; 10], pub size: u32, pub sha256: [u8; 32], pub key: [u8; 32] } // key: SHA-256 of the public key that signed
pub enum Refused { Text, Signature, Key, Crypto(i32) }
pub fn check(text: &[u8], sig: &[u8], keys: &[PublicKey]) -> Result<Offer, Refused>;   // signature first, then the text
pub fn newer(offer: Version, own: Version, highest: Version) -> bool;                   // offer > own && offer >= highest
pub struct Hasher;                                                                      // SHA-256 in pieces, bcrypt
```
The text is parsed only after its signature was found good. `Offer` has no other way of being made.

`Refused::Key` (a well-formed signature by a key that is not built in) and `Refused::Signature` stay apart up to the window: the first can also mean that this copy is too old (4.4).

### 4.4 Keys
- `keys.rs` holds **two** public keys: `MAIN` and `RESERVE`. One good signature by either is enough. The reserve key is used only if the main one is lost or stolen.
- **Until the owner has made them the list is empty.** Then `UPDATES` is false: no request, and no update controls in the window. Everything else can ship.
- **Lost or stolen main key:** the next version is signed with the reserve key, **and so is every later one**. That version drops the old main key, builds the reserve key in as `MAIN` and a newly made one as `RESERVE`. *Why not a new main key at once:* a copy that skipped the version in between does not know it, would refuse every update for good, and would show a false warning.
- **Stolen:** do it at once. Whoever has not updated yet stays exposed only if the thief also controls the GitHub account.
- **A second loss later** strands the copies that are older than the first change. They have to install by hand.
- **Both lost:** installed copies can never update themselves again. Users have to install by hand.
- No private key in the repo, not even one for tests: tests make theirs at run time. `check-repo.ps1` fails on `PRIVATE KEY-----` and on files named `*release*key*`.

## 5. `hushwisp-setup.exe` (owner 1)

### 5.1 One source, two builds
| | With payload | Without |
|---|---|---|
| Made by | `HUSHWISP_PAYLOAD=<folder>` at build time | every other build |
| Name | `hushwisp-<version>-setup.exe`, the download | `hushwisp-setup.exe`, a part of the payload |
| Can | install, update | uninstall, repair a broken update |

- **Payload, a closed list:** `hushwisp.exe`, `hushwisp-ui.exe`, `hushwisp-web.exe`, `hushwisp-setup.exe`, `README.txt`, `THIRD-PARTY.txt`, `LICENSE.txt`. `build.rs` includes the bytes and the SHA-256 of each file. A missing or an extra file stops the build.
- Manifest as in the other programs, with `asInvoker` and the common controls 6. Own icon. Static imports from System32 only, by the same linker flag as the other programs. It covers only static imports, and the setup lies in a downloads folder beside files of others. So the first call in `main` is `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` [S-21], before any COM or window; if it fails, the setup ends. The current folder is set to System32, also so that it blocks no folder from being deleted. A folder `hushwisp-setup.exe.local` beside it may still redirect the common controls [G, I-6]. Whoever can write into the user's downloads can also change the setup itself. The windows are `TaskDialogIndirect`: no toolkit, no window code of our own.

| Argument | Meaning |
|---|---|
| none | with payload: install or update, with windows. Without: exit 2 |
| `--quiet` | no window, no question. Starts hushwisp only if it closed one: then with `--tray`, parked if it was parked, so that `winget upgrade` leaves things as they were |
| `--autostart` | with `--quiet`: also switch on "Start with Windows" |
| `--update --then=<window\|tray\|parked>` | started by the host after a click. Shows only progress and errors |
| `--uninstall [--quiet] [--delete-data]` | section 6 |
| `--recover` | started by the host if an update was interrupted |
| `--version` | exit 0 at once, no side effects |
| `--mock=<id>` | everything in the mock place (5.6) |

Exit: 0 done, 1 failed and put back, or uninstalling has to be done again, 2 bad arguments, 3 hushwisp could not be closed, 4 another setup runs, 5 a newer version is installed, 6 not enough space, 7 Windows did not let the new program run, 8 cancelled, 9 admin rights or another user (5.7).

### 5.2 Installing
1. Rights (5.7).
2. Window: name and version, "Unofficial. Not affiliated with or endorsed by Valve. Using it may cost you your Steam account; the program explains this before it starts anything of Steam.", folder, size. A tick box "Start hushwisp when I sign in to Windows", **off**. Buttons Install and Cancel, Cancel has the focus. Not Windows 10 or 11, 64-bit: an error, nothing is written.
3. After the click, or at once with `--quiet`: check the folder, then open `setup.lock` in it alone (no sharing, deleted on close). Taken: exit 4. *Why a file and not a `Local\` mutex:* a mutex holds for one session only, the folder is shared by all sessions of the user. **"A setup runs" means everywhere below: this file is held.** An installed version that is newer: refused with exit 5. The version is read from `hushwisp.exe` itself, not from the registry. An unfinished update to a newer version counts as that version, unless it is already going back. The same or an older one: go on as an update.
4. Replace the files (5.3), then Start menu entry, entry in "Installed apps", and the start value if ticked.
5. Start `hushwisp.exe`. Never from an elevated process: the core must not run with admin rights because of us. The window then says "Start it from the Start menu."

- The program folder is created new or must already be ours, that is, be empty, hold a `hushwisp-setup.exe`, or hold nothing but names of our closed list, `new` and `old` (a first install that was interrupted). A link (reparse point) in its place, or a foreign folder: refused. Folders above it may be links; many users move theirs. Also refused if Everyone, Users, Authenticated Users or Guests may write into it, as then another user could swap a program. Uninstalling and recovering do not look at these rights: a folder that was opened up later must still be removable.
- `new` and `old` are always made new. If one is there and cannot be emptied by the closed list, for example because it holds a foreign DLL or is a link, the setup ends with exit 1 and changes nothing.
- An unfinished earlier update goes back before the new one begins, and an unfinished first install is taken away, unless its hushwisp answers and so is good. If a locked file stops this, hushwisp is started again after `setup.lock` is free, and so recovers.
- A file that a scanner has to itself for a moment is tried again for 20 s, also for reading and starting.
- Nothing is written into the data folder, `logs` or `update` if one of them is a link.
- Real places come from `SHGetKnownFolderPath`, not from an environment variable that the caller can set.
- **Entry in "Installed apps":** `DisplayName`, `DisplayVersion`, `Publisher`, `DisplayIcon`, `InstallLocation`, `EstimatedSize`, `NoModify`, `NoRepair`, `URLInfoAbout`, `UninstallString`, `QuietUninstallString` (`--uninstall --quiet`).

### 5.3 Replacing the files, without a gap
| Step | Action | If it fails or the power goes |
|---|---|---|
| 1 | Clean `new` and `old` of earlier runs, but only after 5.4 found nothing to do. Free space at least three times the payload | nothing changed |
| 2 | Write the payload to `new`, flush each file, read it back and compare its hash | delete `new` |
| 3 | Run `new\hushwisp.exe`, `new\hushwisp-ui.exe`, `new\hushwisp-web.exe` and `new\hushwisp-setup.exe` with `--version`, 20 s each | delete `new`, exit 7. **The old version was not touched and still runs** |
| 4 | Note whether a host runs and in which state. Run the installed `hushwisp.exe --quit-for-setup` once and wait for it. Then take the host mutex and hold it until step 8, so that no click and no autostart opens a core in between | any answer but 0 counts as exit 3: delete `new`. A running game, an uninstall of a game and a payment page keep the host alive, as always |
| 5 | Copy the other current files to `old`, flush, compare their hashes. Then replace `hushwisp-setup.exe` in one step. **It is never put back:** a newer one can uninstall and recover an older version, and so the journal is always read by a program that knows its format | delete `new` and `old`, start the old version |
| 6 | Write the journal `update.state`: phase `replacing`, both versions, and for each file the old and the new hash. Written to a second name, flushed, renamed | as 5 |
| 7 | For each other file, `hushwisp.exe` last: move the new one over it with `MoveFileExW(REPLACE_EXISTING \| WRITE_THROUGH)`. A locked file is tried again for 20 s, longer than the 15 s that a second start of hushwisp waits for the mutex | go back, or recover |
| 8 | Set the phase to `trying`, write the result (7.5), let the host mutex go, start the new `hushwisp.exe` with `--then`, and wait up to 20 s until a host answers `QUERY_SNAPSHOT` | a crash or no answer: end that process, take the host mutex, set the phase to `back`, put `old` back, write the result, delete the journal, start the old version, exit 1 |
| 9 | Update the entry in "Installed apps". Delete the journal first, then `old` and `new` | the next setup does it |

A first install has no `old`. Its step 4 uses `new\hushwisp.exe`, because a copy from the zip can be running; so does an update whose installed `hushwisp.exe` is missing or damaged. If nothing is to be started (`--quiet` and no host ran, or admin rights), step 8 only runs the installed `hushwisp.exe --version`.

**`--quit-for-setup`, new host argument:** like `--quit`, but it never forces. Phase 1 lets a second Quit end a core that did not answer the first. Whoever clicks **Update** twice, or runs winget twice, would so kill a core under a running game. This request is denied instead (exit 3), and it neither sets nor uses that mark.

*Why step 3 before step 4:* a block by Smart App Control, a scanner or a missing part shows before anything was closed. *Why not one folder per version:* Start menu entry, start value and pinned icon would have to change with each update, or a further program would have to stay in front.

Step 8 ends only the process that the setup itself started, or its successor from the same folder. The answer counts, not the process: a host that gave way to Steam and left a parked successor is good, and so is one that waits on the welcome page.

**While the phase is `trying`, the new version converts no data file to a new format.** Otherwise the old one, once put back, would find its settings and the accepted risk text unreadable. A new format is written only after the journal is gone. A version that meets a format number above its own leaves the file as it is.

### 5.4 After an interruption
`hushwisp.exe` looks for `update.state` beside itself before anything else, also before its mutex. `--version` and the two quit arguments skip this.

| Journal | Setup runs | `hushwisp.exe` |
|---|---|---|
| `replacing`, `back` | yes | exits at once. It must not keep its own file locked; the setup starts it later |
| `trying` | yes | starts normally. This is step 8 |
| any | no | starts `hushwisp-setup.exe --recover` and exits. If that cannot be started, it says "Please install hushwisp again" with the address |

`--recover` holds `setup.lock`, makes sure like step 4 that no host runs, and goes **forward** if each file is either already new or complete in `new`, by its hash, and then does step 8 again, so that a new version which crashes is still put back; in the phase `back`, or if that is not possible, **back** from `old`; if neither is possible it says "Please install hushwisp again" with the address, and deletes nothing. A journal that cannot be read counts as "neither". It has a format number that later versions must keep reading. If the journal cannot be written while recovering, for example on a full disk, it goes on: the hashes show the way.

`hushwisp-ui.exe` and `hushwisp-web.exe` have the version check of Phase 1 already: a mix of versions never works together silently.

### 5.5 App id
- `Coleismole.Hushwisp` on the Start menu entry (`System.AppUserModel.ID`) and in host, window, web program and setup, through `SetCurrentProcessExplicitAppUserModelID` before any window [S-6]. The call sits as a safe function in `hushwisp-log`, as the window has no `unsafe` of its own.
- So all windows share one button, and pinning it pins `hushwisp.exe` and not the window program [S-6, I-1]. A mock process sets no app id.

### 5.6 The mock place
With `--mock=<id>`, every folder is below `%LOCALAPPDATA%\hushwisp\mock-<id>\pc` and every registry value below `HKCU\Software\hushwisp-mock\<id>\pc`. `place.rs` is the only file that knows a real location. Its type holds all of them, and no function takes a path from elsewhere. hushwisp is then started with `--mock=id=<id>`.

### 5.7 Rights
Installing needs no admin rights, but some users start every setup "as administrator", and winget may be run from an elevated terminal. Then the setup would start programs from a folder that any program of the user can write to, and pass admin rights on to whoever swaps a file there.

- **Elevated with a split token** (`TokenElevationTypeFull`): before anything else the setup starts itself again with a token made by `CreateRestrictedToken(LUA_TOKEN)` at medium integrity, waits, and passes the exit code on. Windows allows this without a special right, as it is a restricted form of the own token [S-22]. If it does not work: exit 9, "Please start it without admin rights", nothing written. [I-5]
- **Elevated without a split token** (user account control off, or the built-in administrator): there is no lower level to protect, so it goes on. It does not start hushwisp.
- **Another user than the one at the screen:** a standard user who types an administrator's password would install into the administrator's folders. If the session has a user and it is not ours: exit 9 with the same text.
- **A host that itself runs with a split admin token** offers no update: `Rights`, "hushwisp runs as administrator. Start it normally to update it." A setup without those rights could not close it.

## 6. Uninstall (owner 1)

1. From "Installed apps" or `winget uninstall`. Rights as in 5.7, then `setup.lock`. One program does everything and stays until the end, so that "Installed apps" and winget get the true exit code.
2. Window: "Remove hushwisp from this PC? Steam and your games stay as they are." Tick box **"Also delete my hushwisp data: sign-in, settings, pictures, logs"**, off. Below: "The device 'hushwisp' stays in your Steam account until you remove it there." Focus on Cancel.
3. `hushwisp.exe --quit-for-setup`. Not 0: stop, nothing was removed. If that program is missing or damaged, the host mutex decides: free means nothing runs. Then hold the mutex until the end. An unfinished update is not recovered first; its files are on the list.
4. `hushwisp.exe --repair`: new host argument. It clears our stale entry in Valve's key if an earlier crash left one, exactly as every start does today (`repair_stale`), opens no core, and exits. It runs before the mutex is taken. If it fails, uninstalling goes on. Without it nobody would do it any more.
5. Find the place for the running `hushwisp-setup.exe`, by moving an empty file there: the user's temp folder, else `%LOCALAPPDATA%`, else the parent of the program folder, which is always on the same drive. None: exit 1, nothing was removed. Then delete `hushwisp.exe`, so that nothing has changed if it is still in use, for example in another session. Then the start value and the Start menu entry, **each only if it points into our folder**, then the other files of the closed list except the setup, `new`, `old` and `update.state`. Then the data, if ticked (6). Up to here everything can be repeated from "Installed apps". Last the setup moves itself to that place under a new name, which Windows allows for a running program on the same drive [G, W-1]. Then let go of `setup.lock`, delete the folder **if it is empty**, and last the entry in "Installed apps".
6. With the tick: in `%LOCALAPPDATA%\hushwisp` the known names only: `session.bin`, `session.tmp`, `risk.bin`, `settings.bin`, `update.bin`, `play.bin`, `play.tmp`, `play.bad`, `covers`, `logs`, `web`, `web-kept`, `update`; then the folder if it is empty. The folder must be the one of `SHGetKnownFolderPath`. If `LOCALAPPDATA` names another one, no data is deleted and the last window names both: names such as `logs` or `covers` are too common to delete in an unknown place. If one of these files stays locked for 20 s, the rest is deleted all the same, but the setup, its entry and `logs` stay and it ends with exit 1, also with `--quiet`: cookies that stay must not look like success. A new file of a later phase must be added to this list, and a test compares it with the names in the code.

- **Folders of data:** in `covers`, `logs` and `update` only files whose names fit our patterns. Only `web` and `web-kept` are deleted with everything in them, as the browser part makes the content; and only if they hold `EBWebView`, which goes last so that a second try still knows the folder.
- **Nowhere else a recursive delete.** No step follows a link, and each entry is opened without following links and checked through that handle before it is deleted: a reparse point is removed itself or left, never entered. Anything unknown stays, and the last window names the folder.
- With the tick and a `play.bin`, the window says: "The list of saves that are only on this PC is deleted too."
- `--quiet` keeps the data. Only `--delete-data` deletes it.
- The moved program deletes itself if Windows allows it [G, W-1]; otherwise 0.4 MB stay until Windows cleans up. Outside the temp folder Windows does not do that, and they stay. No script and no `cmd` for it, as that is how malware does it.

## 7. Updates in the host (owner 2)

### 7.1 The choice
`settings.bin` gets version 2: the fields of Phase 4, then `welcome` u8 (number of the accepted text, 0 = none) and `updates` u8 (0 not chosen, 1 off, 2 look once a day). Version 1 is read, with both as 0. `updates` and `welcome` belong to the PC and stay at a sign-out.

Install only by a click. **At 0 and 1 there is no request**, except after **Look now**.

### 7.2 Looking
- At 2: first 10 minutes after the start, then 24 hours after the last try, successful or not. The time is kept in `update.bin`, so that restarts do not add requests. A clock that went back counts as "24 hours over" once.
- No new timer and no new permanent thread. The existing tick compares two numbers. When it is time, a thread `fs-update` makes the requests and ends. A parked host has no tick and does not look; **Look now** still works.
- One look: `GET` of `/Coleismole/hushwisp/releases/latest/download/update.txt` and of `update.txt.sig` from `github.com`. These are two requests, and a new release can appear between them. So if the pair is refused, both are loaded once more before anything is shown. This address always means the newest release that is neither a draft nor marked as a test version [S-7, S-14]. No API of GitHub, no account, no cookie.
- **What GitHub learns:** the IP address, the time, and "hushwisp" with its version as the name of the program. No id, no Steam data, nothing about the PC. GitHub counts downloads.

### 7.3 `hushwisp-net`
A `Site::Updates` that is closed off from the rest: only `GET`, only the three paths made from `brand.rs` and a `Version`, no sign-in header. WinHTTP follows no redirect by itself. We follow at most 4, only `https`, default port, no user name, and only to `github.com` or a host that ends in `.githubusercontent.com`. Seen today: `github.com`, `github.com`, `release-assets.githubusercontent.com` [M]. *Why the ending and not the exact name:* GitHub can rename that host, and old copies could then never update. The signature protects the content, not the host. Addresses of redirects hold short-lived keys and never go to a log.

`download` writes in pieces into a file and hashes meanwhile. It stops at the first byte above the signed size. Limits: 30 s without data, 30 minutes in all.

### 7.4 States
```rust
#[repr(u8)] pub enum UpdateState { Off = 0, Idle = 1, Looking = 2, Found = 3, Loading = 4, Starting = 5, Failed = 6 }
#[repr(u8)] pub enum UpdateWhy { None = 0, Net = 1, NoText = 2, Signature = 3, Size = 4, Disk = 5, Blocked = 6,
    NotClosed = 7, GameRuns = 8, Busy = 9, Payment = 10, WentBack = 11, NotInstalled = 12, Rights = 13, Key = 14, CoreStuck = 15 }
// Host to window: Update { state, why, version, date, size, percent, choice, last_look }
// Window to host: UpdateAct { Look, Install(version), Cancel, Skip(version), OpenPage }, SetUpdates(choice), SetAutostart(bool)
```
`PROTO` gets the next free number. `Install` holds the version that the question named. If it is no longer the offered one, it is refused.

`update.bin`: `FSU1`, time of the last try, highest version ever seen with a good signature, skipped version, version that went back. Written like the vault. Missing or damaged: as new, with `highest` = own version. With `highest` goes the hash of the key that signed it, and **it counts only while that key is built in**: a thief of a key could otherwise sign version 65535.65535.65535 once and lock every copy out of updates for good, even after a new install by hand.

**A version cannot be taken back** by marking an older one as the latest: copies that have seen the newer one refuse it. The owner publishes a higher number instead.

### 7.5 After the click
1. **Refused** while a game runs, once Phase 5 is built also while bit 0 or 1 of its `QUERY_PLAY` is set (a run is open or a save is on its way; `--quit-for-setup` is denied then too), while an order to remove or verify a game runs, during a sign-in, while the web window is in payment mode, while the core has not answered a Quit, or with admin rights (5.7). The window says which. All of it is checked again when loading is finished, as that can take minutes. If a game or a payment starts even later, `--quit-for-setup` is denied and the old version simply goes on.
2. Load and check the pair of 7.2 again. If version or hash is no longer the one of the question: back to `Found`, with a new question. Then load the setup into a new folder `<data_dir>\update\<version>`; an old one is emptied first, and if that fails: `Failed`. A wrong size or hash: delete, `Failed`.
3. Open the finished file for reading so that nobody can write, replace or delete it (`FILE_SHARE_READ` only). Hash it once more **through this handle**, and keep it open until the setup has been started from it.
4. Start it with `--update --then=...`, by its absolute path, without inherited handles, with System32 as the current folder. If Windows refuses the start: `Blocked`, and the running version goes on. The host watches the process: if it ends while the host still runs, its exit code becomes the `UpdateWhy`. Everything else, including the order to quit, comes from the setup through `hushwisp.exe --quit-for-setup`: the way out that is tested since Phase 1.
5. The setup writes its result to `<data_dir>\update\result` **before** it starts a program in step 8, as that one reads it. The code there is 0, the exit code of the setup, or 10 if the new version was tried and did not start: only then does the window say so, and the version is not offered again. The host shows it once. It deletes the folder when no setup runs any more, because the setup is still working from inside it: at the next tick after that, or at the next start.

**What runs meanwhile**

| Situation | What happens |
|---|---|
| A game download runs | the question says that it stops. It ends like a Quit in Phase 3: the files stay, our list is lost, Steam or a new click goes on |
| Stock Steam starts while loading | takeover as always. The loading ends, and the file is deleted |
| Stock Steam starts during the replacing | no core of ours runs then. The new host sees Steam and parks |
| The host was parked before | `--then=parked`: it comes back parked. Only Resume opens the core |
| The user signs out of Windows or cuts the power | 5.4 |
| A text is being sent | Quit waits up to 2 s for it, as in Phase 4 |
| The web window is open | it closes. The question says so |

### 7.6 Where it is not offered
hushwisp can replace itself only if it runs from the folder in `InstallLocation` and `hushwisp-setup.exe` is beside it. Otherwise `NotInstalled`: the window shows the new version and **Open the download page**. A copy installed by winget is a normal installation and can do both.

### 7.7 Who can do what
| Attacker | What stops him | What he still can do |
|---|---|---|
| In the network | https, then the signature | hold back the news of a version |
| Has the GitHub account, or a changed release | the signature. Published releases are also locked, if the owner has switched that on [S-15] | hold back versions; put a bad setup on the page for **new** users, who have no key yet |
| Offers an old, really signed version | `newer`: above the own and not below the highest ever seen; the setup refuses too (exit 5) | give a copy that has never seen the newer one an older version that is still above its own |
| Has the main key only | he also needs the account, or a place in the network with a false certificate | nothing yet; see 4.4 |
| Another user of the PC, or a program without admin rights beside an elevated setup | rights of the folder (5.2), no admin rights (5.7) | nothing |
| Has both | **nothing** | everything. This is why the key is not on GitHub |
| Has slipped bad code into the repo or the build | review, pinned actions, the owner's look before signing (11.3) | everything, if the owner signs it |
| Runs as the user on the PC | nothing, as with every program in a user's folder | everything |

**Holding back** cannot be prevented without signing something new all the time. The window always shows when hushwisp last looked, and the date of the version it runs.

## 8. First run (owners 2 and 3)

**Today, starting `hushwisp.exe` opens Valve's core at once. From now on, nothing of Steam is loaded before the user has read the risk.** The page is in the program and not in the setup, because winget and the zip show no setup window.

- `ParkReason::Welcome`: with `welcome` below the number of the current text, the host starts parked in place, opens no core, and opens the window even with `--tray`. After **Start hushwisp** it goes on like Resume. A new number is used only if the risk itself changes.
- A mock skips it, so that no test and no measurement changes. Mock key `welcome=1` shows it. A run of the bench with the real core ends with exit 2 if the page is still due.

**Page 1, before the core**

| Part | Content |
|---|---|
| Steam | "Steam was found on this PC. Your library folders and games appear by themselves; nothing is copied or changed." Or "Steam is not installed for this Windows user." with **Get Steam**, which opens Valve's page in the browser, and **Look again** |
| Risk | see below. Box "I have understood this", not ticked. **Start hushwisp** works only with it |
| Updates | two choices, **neither is preselected**: "Look for a new version once a day. This asks github.com, which then sees your IP address." / "Do not look". Needed for **Start hushwisp** |
| Notices | "Off", "Without a name", "With the name of the friend". Preselected as in Phase 4: without a name |
| Start with Windows | tick box with the present state. Only for an installed copy |

**Risk, exact text:**
- "hushwisp is unofficial. Valve did not make, check or approve it."
- "It may break the Steam Subscriber Agreement. Valve can restrict or close accounts for that. You could lose access to your games."
- "Quit hushwisp before you play. Cloud saves have not been tested with it."
- "While it runs, updates that Steam starts by itself are held back."
- "When you open Steam, hushwisp gives way."

**Page 2, after the first sign-in:** the own state for friends, with the texts and choices of Phase 4, 8.2, plus **Decide later**. *Why not on page 1:* Phase 4 sets this choice back whenever a new sign-in is stored (7.2 there), so an earlier answer would be lost. It appears only if `MAY_ANNOUNCE` is on.

**Taking over an existing Steam:** there is nothing to import. The core reads the user's own Steam folder. hushwisp finds it as before through `SteamPath`; no search of the disk, no choice of a folder. **The sign-in of Steam is not taken over:** the user signs in once by QR code, and page 1 says so.

## 9. Window (owner 3)

- **New tab Settings:** updates, start with Windows, notices, all with the texts of page 1. It gets the next free `Ctrl` number. The notice choice of the Friends tab becomes a pointer to it.
- **About:** version, date and commit, **Look now**, time of the last look, licence, third-party licences (opens `THIRD-PARTY.txt`), address of the project.
- **Found:** a strip in the window, "Version 0.6.0 of 1 February 2027 is available." with **Update**, **What is new** (opens the release page in the browser) and **Skip this version**. One balloon per version, only if notices are not off.
- **Question,** focus on Cancel: "Update to version 0.6.0? hushwisp loads 13 MB from GitHub, closes, and starts again. A running download stops, and the list of downloads is lost." **Update** / **Cancel**.
- Every `UpdateWhy` has a text. Two that matter: Signature: "The new version is not signed by us. It was not installed. Please do not install it by hand either, and look at the project page." Key: "The new version is signed with a key that this version does not know. It was not installed. The project page says whether the key was changed." WentBack: "Version 0.6.0 did not start on this PC. Version 0.5.0 was put back." It is not offered again.
- **Start with Windows:** the line `"<folder>\hushwisp.exe" --tray`, shorter than 260 characters [S-16]. Windows can start it late [S-16], or not at all if the user has switched it off in Task Manager; the tick box says "Windows' own list of startup apps can still switch this off." If Steam also starts with Windows, hushwisp parks itself; the text says so. We do not look into that setting of Steam.

## 10. Logging (all owners)
Allowed: state, `UpdateWhy`, exit codes, Windows and WinHTTP codes, ms, whole percentages, version numbers. Never: an address, a path, a header. The setup writes `setup.log` in the same folder and form. It is closed before data are deleted.

## 11. Release (owner 3)

### 11.1 Workflow `release.yml`
Runs on a tag `v*`. It fails if the tag is not the workspace version, or if the commit is not on `main`.

| Job | Rights | Does |
|---|---|---|
| `check`, `attended`, `release` | `contents: read` | the jobs of `ci.yml`, called as a reusable workflow. **Without any cache:** an earlier, weaker run must not be able to put something into a release |
| `install` | `contents: read` | 12.3 with exactly the files of `release` |
| `draft` | `contents: write`, `id-token: write`, `attestations: write` | runs no code of the repo. Takes the finished files, makes the proof of origin with `actions/attest`, and puts a **draft** release online. It does not publish it. **Its token could:** GitHub has no right for drafts only [G]. The signature is the barrier, not this job |

- Order in `release`: build three programs and the setup without payload; `sign.ps1`; `package.ps1` (texts, zip); build the setup with this payload; `sign.ps1`; `release-text.ps1` writes `update.txt`; `SHA256SUMS`.
- Actions are pinned to a full commit as before. New: `actions/attest`, `actions/download-artifact`. No secret is stored on GitHub; the token of the run is enough.
- Files of a release: `hushwisp-<v>-setup.exe`, `hushwisp-<v>-x64.zip`, `SHA256SUMS`, `update.txt`, and from the owner `update.txt.sig`.
- `ci.yml` on branches also builds the setup and runs the job `install`, but never makes a release.

### 11.2 Once, by the owner
In his own terminal, not through an agent, with two empty USB sticks:

1. Format both sticks with **NTFS**. `ssh-keygen` refuses a secret key whose file others may read, and a stick with FAT32 or exFAT, the usual state, has no file rights at all [S-23]. This erases the sticks.
2. `ssh-keygen -t ecdsa -b 256 -C hushwisp-main -f <stick 1>\hushwisp-main`, and `hushwisp-reserve` on stick 2. Each with its own long passphrase, kept in a password manager.
3. A second copy of each on another medium in another place, also NTFS. A copied file takes over the rights of the new place, so for each: `icacls <file> /inheritance:r /grant:r "%USERNAME%:F"` (in `cmd`). The key files never go to the PC's own disk, a cloud folder, the repo or a chat.
4. **Try all four files:** sign any text with each and check the signature. A copy that was never tried is no copy.
5. Give the lead the two files that end in `.pub`. They are not secret. The lead puts them into `keys.rs`, and the owner compares them there with his files.
6. Install GitHub's tool `gh` and sign in to it. 11.3 needs it.
7. On GitHub: two-factor sign-in, preferably with a security key; switch on immutable releases, a rule that only he can make `v*` tags, and one that `main` changes only through a pull request with green checks.

**While a key stick is in the PC, no agent and no other program that he does not need runs.** Everything that runs as him can read the file and what he types.

### 11.3 For every release, by the owner
1. Push the tag, wait for the draft.
2. Download all its files in the browser into one empty folder.
3. Run `tools\release-sign.ps1 -Folder <folder> -Key <stick>\hushwisp-main`. It checks: names, size and hash against `update.txt`; the version above that of the last release; the commit is the tagged one and is on `main` **in his own clone**; the key file is not inside the repo. Then `gh attestation verify` for the setup, with `--repo`, `--signer-workflow` (`release.yml`), `--source-ref` (the tag), `--source-digest` (the commit from his own clone) and `--deny-self-hosted-runners`. Without these, any workflow or commit of the repo would pass [S-24]. **Without `gh`, or if it fails, the script does not sign:** nothing else connects the file with the commit, and whoever has the GitHub account could put his own setup into the draft and get it signed. Then it shows version, commit and hash, and calls `ssh-keygen -Y sign`, which asks for the passphrase itself. The script never sees it. It accepts only the `MAIN` key of the version that is signed: any other would lock out older copies (4.4). The proof of origin is checked for the setup, the zip and `update.txt`. Last it checks the new signature with the built-in public keys.
4. Upload `update.txt.sig` to the draft, publish as a test version, try it on one PC. Then mark it as the latest release; GitHub allows that also for a locked one [S-15]. **Only now do installed copies see it.** Publishing locks the files: a release published without its signature, or a faulty one, cannot be mended, and its tag cannot be used again [S-15]. The way on is a new version number.

*What the signature means:* the owner says "this file came from this commit, and I want it on every PC". **He must not sign a release that he did not start himself.**

## 12. Tests and order of work

### 12.1 Without a PC being touched
- **update:** golden files made by the real `ssh-keygen`; every field wrong alone; cut at every byte; additional bytes; another namespace, hash, key type; r and s with 33 bytes, 0, negative; 100,000 random buffers; each line of the text missing, doubled, moved; table for `newer`, also with a `highest` from a key that is gone; a change of keys over three versions, with the middle one skipped.
- **journal (pure):** for every step of 5.3 a stop before, in and after it: the plan of 5.4 always ends with one whole version. `hushwisp.exe` exists in every state. Every phase with and without a running setup (table of 5.4), a journal cut at every byte, a format from the future.
- **setup (mock place):** install, the same again, update, refused downgrade, uninstall with and without data; **killed at every step** (a hook only in test builds), then `--recover`; a locked file for 5 s and for good; a full disk; a link in place of the folder, of `old` and of `covers`; a foreign file in both folders survives; a new version that crashes, hangs, or exits at `--version`; two setups at once, also in two sessions; a start of hushwisp at every step; a new version that crashes, with the power cut in `trying`; settings still readable after going back; a foreign DLL in `new`; a start value and a Start menu entry that point elsewhere survive; another `LOCALAPPDATA`; umlauts and spaces in the path.
- **Border test:** a list of all paths and keys opened by the setup in the mock place, taken from `place.rs`; none is outside.
- **host (mock):** the mock never uses the network. Its key `update=<folder>` gives it files instead, and `update_key=<hex>` a public key; both exist only with `--mock`. No request at 0 and 1; at most one per 24 h over 20 restarts; clock back; every refusal of 7.5; a file swapped after the check cannot be started; takeover, Quit, sign-out and loss of the window in every `UpdateState`; `Install` with an old version; two `--quit-for-setup` in a row with `step_hang_after` and with `games=1` never end the process; the pair changed between its two requests; a game that starts while loading.
- **net:** redirects to `http`, another host, `github.com.example.org`, `xgithubusercontent.com`, a port, a user name, a fifth one: all refused. A server that sends too much, too little, nothing.
- **window (headless):** both pages at both sizes and themes; **Start hushwisp** stays off without the box and the choice; each `UpdateWhy` has a text; focus on Cancel.
- **Before the consent:** with `welcome` 0 `Site::open` is never called, in every way of starting: none, `--tray`, relaunch, after recover.

### 12.2 Static rules
- **`pe`** knows four programs. The setup may hold no name of a Valve interface, and all four import only from System32.
- **`check-repo.ps1`:** borders of section 3; no private key; `settings.bin`, `update.bin`, `update.state` as private names; `https://github.com/` in a `.rs` file only in `brand.rs`; product name and app id nowhere else than in `brand.rs`, resources and manifests.
- **`package.ps1`:** four programs, the closed list of 5.1, 25 MB for the setup as well as the zip. The dependency tree of the setup goes into `THIRD-PARTY.txt`. **It fails without `LICENSE`** when called for a release.

### 12.3 Job `install`: the real places, on a throwaway machine
`tools/install-test.ps1` runs only if `GITHUB_ACTIONS` is `true` and no Steam is installed, and ends otherwise. It notes the user's registry and folders, then: quiet install; checks entry, shortcut with its app id, no start value; starts and quits the program; updates from a setup with a lower version built in the same job; once more with a new version that does not start; uninstalls with data; compares. Once more as `--quiet` with a host running, which must be back in the tray. These machines run with admin rights and without a split token [G], so 5.7 is tested by I-5. Nothing of ours may be left except the moved setup in the temp folder, and nothing else may have changed.

### 12.4 Budgets

| What | Limit |
|---|---|
| Setup, zip | 25 MB each |
| Tray, all scenarios of Phases 1 to 4 | **unchanged**: 100 MB, 150 MB, 0.5% CPU, 1 own wakeup per second with the real core |
| `upd-after`, new: a look and a cancelled loading, then settle, with the mock | as `in-tray` |
| Loading, host | at most 8 MB private above `in-tray` (assumption; change it once after the first honest measurement) |
| Time without a core during an update | reported; 10 s expected [G] |
| First install, from click to window | reported |

The mock reads files instead of the network, so W-2 measures the memory that WinHTTP keeps after a look.

### 12.5 Order
1. Owner 2 lands `brand.rs`, `--repair`, `--quit-for-setup`, the messages and settings version 2. Owner 1 lands the API of 4.3 and the arguments of 5.1.
2. Owners 1 to 3 in parallel against the mock.
3. Integration, job `install` green.
4. Review: one reviewer for everything that verifies, one for everything that replaces and deletes, one for this spec against the code.
5. Tests with the owner, keys, first test release. 6. Report.

**What can be built before Phases 4 and 5 are merged**

| Now, touches no file of theirs | After Phase 4 | After Phase 5 |
|---|---|---|
| `crates/update` whole; `crates/setup` whole, with a list of programs that comes from the payload folder; `install-test.ps1`; `release-sign.ps1`, `release-text.ps1`; `release.yml` as a file that no tag triggers yet; drafts of winget manifest and README | `settings.bin` 2, messages, host part, welcome page, Settings tab, app id in the web program, changes to `ci.yml`, `package.ps1`, `check-repo.ps1`, bench | final numbers and names, list of data files, risk text, README |

The two new crates change `Cargo.lock`, so they go into the workspace with a small commit of their own, agreed with owner 1 of Phase 4.

## 13. Tests with a real PC

None of them has to sign in to Steam. They run in Windows Sandbox or on another PC. The sandbox is a Windows feature that has to be switched on with admin rights and a restart, if it is not on yet: also a decision of the owner. On the owner's PC only after he has said yes.

| # | Test | Record |
|---|---|---|
| **I-1** | install, pin to the taskbar, start from there, open the web window | one button; the pin starts `hushwisp.exe` |
| **I-2** | download the setup with Edge | what SmartScreen and Edge show, for the README |
| **I-3** | with Smart App Control on, if such a PC is at hand | exit 7 and its text, before anything was closed |
| **I-4** | start with Windows, with and without Steam doing the same | parks cleanly; ms until the icon |
| **I-5** | the setup "as administrator", and from an elevated terminal with `--quiet` | it goes on without the rights; files belong to the user; exit code passed on |
| **I-6** | the setup in a folder with a false `comctl32.dll`, `version.dll`, `propsys.dll` and a folder `<name>.local` | which of them are loaded. A DLL must not; the folder is recorded |
| **W-1** | uninstall by "Installed apps" | what is left in the temp folder |
| **W-2** | a look with the real network, 10 minutes later the memory | as before within 1 MB, else open WinHTTP in a short process of its own |
| **W-3** | a whole update between two test releases, signed with the real key | no question by Windows, time without a core, version afterwards |
| **W-4** | the same with stock Steam started in the middle | parked, whole version |

W-3 cannot use the normal address, which leaves out test versions. It runs with an `attended` build and the host argument `--update-from=<tag>`: the same path, but the address of that tag, with `UPDATES` on. Such a build is never packaged.

Before W-3 has passed, `UPDATES` stays false in what is published as the latest release. The first public version can so be one that does not update itself; its users then install the second by hand.

## 14. winget

- **After the first public releases, not before,** and only by the owner: the request goes to `microsoft/winget-pkgs` in his name. Files are kept in `packaging/winget` as templates; `release-text.ps1` fills in version, address and hash.
- **Unsigned programs:** the published policies do not ask for a signature [S-18]. They ask for: a quiet install, https, the maker's own address, a correct uninstall, as admin and as normal user, and a pass of several virus scanners [S-3]. A false alarm there blocks us until that maker corrects it [S-3]. Microsoft can refuse for any reason [S-3].
- **What can fail for us:** foreign names need a right to use them (2.2 of the policies), so the product name matters. "Must be testable" and "no risk for the user" are matters of opinion with an unofficial client. A privacy page is wanted [S-18]: the section of the README. `License` is a required field [S-19], so **no winget without a licence**.
- **Manifest 1.28.0** [S-19]: `InstallerType: exe`, `Architecture: x64`, `Scope: user`, `Silent` and `SilentWithProgress` = `--quiet`, `ProductCode: hushwisp`, `PackageName` and `Publisher` exactly as in "Installed apps", address of the setup with its version in it. `RequireExplicitUpgrade: true`, as hushwisp updates itself [S-20]. **Not** `elevationProhibited`, because the test also runs as admin; the setup then gives the rights up (5.7). `ExpectedReturnCodes` maps 3, 4, 5, 6 and 8 to winget's own texts; take the names from the schema and check them with `winget validate`.
- **`winget upgrade` closes a running hushwisp without a question** and brings it back in the tray. A download list is lost. The text of the package says so. With a game or a payment page it ends with exit 3 and changes nothing.
- The text of the package names the risk in its second sentence.

## 15. Licences and README

- **Ours: open, the owner decides.** Without a licence nobody may pass the program on, and winget is not possible. Recommended: MIT. It fits all parts we use. It does not cover the name.
- **Slint:** the royalty-free licence asks for the "About Slint" widget. It stays in About.
- **Others:** `THIRD-PARTY.txt` as before, plus the setup. WebView2 loader as in Phase 4. No GPL.
- **README for users,** in this order: what it is and what it is not; the risk; what Windows shows and how to compare the hash; installing by setup, winget, zip; first run; updates, what GitHub learns, how to check a signature oneself with `ssh-keygen`; uninstalling and what stays; data; below that the part for developers. The sentences "no releases" and "not meant for users" go only when the owner publishes.

## 16. Known risks that stay
- **Unsigned.** Every version starts without reputation. Some users cannot run it at all, and others learn to click through a warning. A certificate is the only real answer.
- **The first download is not protected by our key.** Who has the GitHub account can give new users a bad setup. The hash is on the same page. winget compares its own.
- **The owner is one person.** Key lost, or no time: no updates. The reserve key covers only the first.
- **He signs what CI has built.** If CI or a dependency is bad, the signature confirms it. Building the same bytes on a second machine would show it; whether that works with our tools is untested, and is a task for the parity phase.
- **ECDSA** needs good random numbers for each signature. That is up to OpenSSH and Windows.
- **Our own setup is new code that deletes files.** The closed lists, the mock place and the job `install` are the protection. Inno Setup is the way out (2.1).
- **`MoveFileExW`** is not documented as unbreakable at a power cut. The hashes in the journal find such a case; at worst the user installs again. If `hushwisp.exe` itself is the damaged file, it cannot even say so.
- **A first start that answers is taken as good.** A new version that fails only later, for example at sign-in, is not put back. The test version of 11.3 is the protection.
- **An update stops a download list and closes the web window.** The question says so.
- **More users mean more attention.** Installer and winget make hushwisp more visible to Valve than anything before. Phase 1 said that builds are not for users; the live tests of Phases 3 and 4 decide whether that can change.

## 17. Sources
1. SmartScreen, certificates, Smart App Control: https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation
2. https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview
3. winget, sending in and tests: https://learn.microsoft.com/en-us/windows/package-manager/package/repository
4. Curves in Windows: https://learn.microsoft.com/en-us/windows/win32/seccng/cng-named-elliptic-curves
5. https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptverifysignature
6. App ids: https://learn.microsoft.com/en-us/windows/win32/shell/appids
7. Address of the latest release: https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases
8. Unsigned MSIX: https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package
9. Inno Setup: https://jrsoftware.org/isinfo.php
10. Its licence: https://raw.githubusercontent.com/jrsoftware/issrc/main/license.txt
11. NSIS: https://nsis.sourceforge.io/Features
12. WiX fee: https://raw.githubusercontent.com/wixtoolset/wix/main/OSMFEULA.txt
13. SignPath: https://signpath.org/terms.html
14. "Latest" leaves out drafts and test versions: https://docs.github.com/en/rest/releases/releases
15. Immutable releases: https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases
16. Run key: https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys
17. Proof of origin: https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations
18. winget policies: https://learn.microsoft.com/en-us/windows/package-manager/package/windows-package-manager-policies
19. winget manifest: https://learn.microsoft.com/en-us/windows/package-manager/package/manifest
20. Its installer fields: https://github.com/microsoft/winget-pkgs/blob/master/doc/manifest/schema/1.28.0/installer.md
21. DLL search: https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-setdefaultdlldirectories
22. Restricted token: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessasuserw
23. Check of key files in Windows' OpenSSH: https://github.com/PowerShell/openssh-portable/blob/latestw_all/contrib/win32/win32compat/w32-sshfileperm.c
24. https://cli.github.com/manual/gh_attestation_verify

## 18. Only the owner can decide or do

| # | What | Needed before | Our suggestion |
|---|---|---|---|
| 1 | Product name, without "steam" | the first public release; costly afterwards | choose now |
| 2 | Licence of our code | a release, winget | MIT |
| 3 | Whether there is a public release at all, and when | step 5 of 12.5 | after the live tests of Phases 3 and 4 |
| 4 | Make both keys and keep them (11.2) | `UPDATES` on | together with 1 |
| 5 | GitHub: two factors, locked releases, rules for tags and `main` | first release | now |
| 6 | Sign and publish each release (11.3) | each release | never sign one that he did not start |
| 7 | A certificate, cost and proof of identity | never strictly | after the first feedback |
| 8 | Send the package to winget; report false alarms to scanners | winget | after two good releases |
| 9 | The name shown as publisher | first release | the GitHub name, no private name |
| 10 | Tests of section 13 on his PC, or switching on Windows Sandbox | W-3 | a sandbox where possible |
| 11 | Install `gh` and sign in; two sticks that may be erased, two more media | the first signed release | with 4 |

## 19. Done means
- CI is green on a clean clone, including the job `install`: after uninstalling, nothing of ours is left but the moved setup in the temp folder, and nothing else has changed.
- The setup has at most 25 MB, asks for no admin rights, and passes `pe`.
- Killed at every step of 5.3, the mock place ends with one whole version.
- No changed text, signature or setup was accepted in any test, and no older version either.
- With the choice "off" or none, a test proves that no request is made. Before the consent, no core is opened.
- The signed-in tray is inside its budget, also after a look for updates.
- W-1 to W-4 and I-1 to I-6 are recorded, or recorded as not possible. `UPDATES` has the value that W-3 allows.
- There is no private key in the repo or its history, and no secret on GitHub.
- `docs/phase6/REPORT.md` says what is published, what is switched off, and what waits for the owner.

## 20. What the review changed
| Found | Now |
|---|---|
| The new `hushwisp.exe` was started while the journal still existed, and would have gone to recovery instead of starting | two phases (5.3, 5.4) |
| `--recover` had to replace the program that was running, or an old one had to read a newer journal | the setup is replaced before the journal and never put back |
| An elevated setup started programs from a folder that the user can write to | 5.7 |
| A second click on **Update** could force a core to end under a running game | `--quit-for-setup` |
| After a change of the main key, copies that skipped one version were locked out | sign on with the reserve key (4.4) |
| One signature by a stolen key could block updates for good | `highest` belongs to a key (7.4) |
| The owner could be made to sign a foreign file if `gh` was missing | no signature without the proof of origin (11.3) |
| The key files did not work on usual sticks | NTFS, rights, a try (11.2) |
| A version put back could not read converted settings | no conversion while `trying` |
| The uninstaller left winget without a true exit code, and trusted an environment variable for the place of the data | 6 |
| `winget upgrade` left hushwisp closed | `--quiet` brings it back |
| Uninstalling could never finish if `Programs` is on another drive | a third place, tried before the first deletion (6) |
| Uninstalling left cookies and reported success, or was cut off with all data still there | the data before the setup, exit 1 if some stay (6) |
