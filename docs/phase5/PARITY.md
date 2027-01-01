# Parity checklist

What Steam's desktop client on Windows offers, and what hushwisp makes of it. State: the end of the building of Phase 5,
2027-01-01, before its live tests. The facts about Steam are those of 2026-12-30.

**Source of the feature names:** the English texts and the menu code in Steam's window scripts (`Steam\steamui`, client package on
the PC of this repo), read as files. Names in **bold** are Steam's own labels. Features that need SteamOS or a Steam Deck
(Wi-Fi, Bluetooth, brightness, OS updates, lock screen, frame limit) are left out. Nothing was started or tested for this list.

**Marks:** [B] name or text seen in a Valve program, [B-js] in Valve's scripts, [S] public source, [L] live test of this repo,
[G] guess. A method marked [B] exists; that says nothing about its parameters or whether it works in our host.

**Layer:** *core* = a call or message through `steamclient64.dll`. *own* = our code. *web* = Steam's page in `hushwisp-web`.
*none* = no way found that fits the rules.

**State:** *done* = works with the real core or needs none. *off* = built and proven with the mock only; a gate keeps it switched
off with the real core until a live test has passed. *part* = some of it. *web* = Steam's own page, which the web window can show
since Phase 4; single pages were not tried one by one. *left out* = decided against, the reason stands there. *missing* = not
built. P2 to P6 name the phase. R and G are the live tests of section 16 of the Phase 5 spec.

**Proposal:** *now* = the next step for it. *later* = possible, after that. *web* = leave it to Steam's page. *never* = the evidence
says no; the user opens stock Steam for it. Everything that changes something needs its own live test before its gate opens.

**Counts:** 177 rows. *Done* 31, *Off* 17, *Part* 13, *Web* 21, *Left out* 4, *Missing* 91. A row can hold several small functions, so these are no percentages of Steam.

**What is switched off, and why:** hushwisp starts no game yet, and **Start in Steam** is off too. No test with the real core has
shown that a cloud save survives a start by hushwisp, and a lost save cannot be brought back. Achievements, DLC, the cloud line and
the launch options only read, but their calls have never run against the real core. Accepting a licence and saving the launch
options change what stock Steam uses, too. All gates are listed in section 15 of the [Phase 5 spec](SPEC.md).

## 1. Account and start

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| **Sign in with Mobile App** (QR) | Sign in with the phone | own, then core `SetLoginToken` [L] | done, P2 | - |
| **Sign In** with password and Steam Guard | Classic sign-in | own | part, P2: built, hidden, L-9 open | now: run L-9 |
| **Remember me on this device** | Saved sign-in | own, DPAPI [L] | done, P2. Always on, no choice | - |
| **Sign Out** | Ends the sign-in | own + core `LogOff` | part, P2: L-8 open | now: run L-8 |
| **Change Account**, **Add Account**, **Remove Account** | Several saved accounts | own: one `session.bin` per account; core log-off and log-on | missing | now |
| **Go Offline**, **Go Online** | Play without a connection | core `SetOfflineMode`, `CanLogonOffline`, `LogOnOffline` [B]. The setting is shared with stock Steam [G] | missing | now, only after a live test |
| **Require PIN** for saved credentials | PIN per account on this PC | own | missing | later |
| **Change Password**, email, phone, Steam Guard, backup codes, **Deauthorize All Devices** | Account security | web: Steam opens its pages for it [G] | web | web |
| **Account Details**, **View My Wallet**, **Add Funds** | Purchases, balance | web; balance also core `BGetWalletBalance` [B] | web | web |
| **VAC Status** | Shows bans | core `IsVACBanned` [B] | missing | web |
| **Run Steam when my computer starts** | Autostart | own. Never touch Steam's own entry | done, P6: hushwisp itself, only when installed by the setup | - |
| **Steam Client Language** | Language of the window | own; ours is English only | missing | later |
| **Check for Steam Client Updates**, **Client Beta Participation** | Updates Valve's files | none: done by `steam.exe` [G]. hushwisp hands over | missing | never. Evidence: the core's list has no method that updates the client itself [B] |
| Update of hushwisp itself | - | own | done, P6. Not yet tried with a real release | - |
| **Steam Subscriber Agreement**, **Privacy Policy**, **Legal Information** | Texts | web | web | web |

## 2. Library

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| Game list, covers, **Search** | Shows owned games | core + own [L] | done, P2 | - |
| **Sort By** name, playtime, last played | Order | own | done, P2 | - |
| **Installed Only**, tools and demos | Simple filters | own | done, P2 | - |
| **Show Advanced** filter: genre, players, features, controller, Deck | Filters by store data | core `GetAppData` [B] | missing | later |
| Sort by size, release date, Metacritic | More orders | core `GetAppData` [B] | missing | later |
| **Favorites** | Marks games | core message `CloudConfigStore.Download/Upload` [B-js], namespace shared by all devices | missing. Moved to the next phase by the lead; the message exists | next phase: read; writing after a test |
| **Collections**, **New Collection** | Own groups | the same | missing, the same | next phase: read; writing later |
| **Dynamic Collection** | Collection from a filter | the same, plus our copy of the filter rules | missing, the same | next phase: show the name; its games later |
| **Hide this game**, **Hidden Games** | Takes a game out of the list | the same (a collection called hidden) [B-js] | missing, the same | next phase: respect it; writing later |
| **Recent Games**, **Play Next**, **What's New** | Start page | own for recent; the rest are server messages [G] | missing | later: recent. web: news |
| **Small Mode** | Narrow list | own | missing | later |
| **Shared Libraries**, **Group by Library** | Games of the family | core list [L-5: count differs]; names of lenders are private | part, P2: installed ones appear | later |
| **Add a Non-Steam Game** | Own programs in the list | core `AddShortcut`, `GetShortcutInfos`, `RemoveShortcut` [B]; stored in Steam's `shortcuts.vdf` [B] | missing | later: show and start; adding after that |
| **Set custom artwork**, custom sort name | Own pictures | core `SetShortcutSortAs` only for non-Steam; artwork lies in Steam's `userdata` [G] | missing | later: only read |
| **Activate a Product on Steam** | Adds a key | web (store page). Core `PurchaseWithActivationCode` [B] | web | web |
| **Redeem a Steam Wallet Code**, **Manage Gifts and Guest Passes** | Money, gifts | web [B-js: they open pages] | web | web |
| **Remove from account** | Gives a licence up for good | web. Core `CancelLicenseForApp` [B] | missing | web |
| **Mark as Private** | Hides activity from others | server message `ToggleAppPrivacy` [B-js], changes what others see | missing | later |
| **CD keys** | Shows a key | core `GetLegacyCDKey` [B] | missing | later |
| **Soundtracks**, **Music Player** | Plays albums | core `IClientMusic` controls it [B]; what plays the sound is not checked | missing | later, last |

## 3. Game page and right-click menu

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| State, **Play Time**, **Last Played**, size, folder | Facts | core [L] | done, P2/P3 | - |
| Right-click menu of a game | Play, Add to, Manage, Properties | own | done, P5: Details, Open folder, Store page, Workshop, Achievements, Verify files, Uninstall. Proven with the mock | - |
| **Browse local files** | Opens the folder | own, path from the core | done, P5, as **Open folder**. Proven with the mock | - |
| **Add desktop shortcut** | Icon on the desktop | own. Steam writes `steam://rungameid/<id>` [B], which would start stock Steam; ours must point to hushwisp | missing: useless while hushwisp starts no game | after **Play** |
| **Achievements** | List with progress | core `GetNumAchievements`, `GetAchievement`, `GetAchievementDisplayAttribute` [B] | off, P5: gate `PROVEN_READ`, needs R-1 | now: R-1 |
| **Global Achievements**, compare with friends | Percentages | core `RequestGlobalAchievementPercentages`, `RequestUserStats` [B] | missing | later |
| **Cloud Status** | Up to date, conflict, failed | core `GetRemoteStorageSyncState` [B] | off, P5: gate `PROVEN_READ`, needs R-1 | now: R-1 |
| **Friends who play** | Friends and the game | core `GetCountFriendsWhoPlayGame` [B] | missing | later |
| **DLC** list on the page | Shows DLC | core `GetDLCCount`, `BGetDLCDataByIndex` [B] | off, P5: gate `PROVEN_READ`, needs R-1 | now: R-1 |
| **Activity**, **Updates**, news | Feed | web | web | web |
| **Community Content**, **Guides**, **Discussions**, **Support**, **Market**, **Points Shop** | Links | web | web | web |
| **Store Page**, **Workshop** | Links | web | done, P4: in the web window | - |
| **Trading Cards**, badges | Progress | web | web | web |
| **Notes** | Own notes per game | none by a core call: the jobs `GameNotes.*` are in `SteamUI.dll` [B]. Kept in the cloud [B-js] | missing | later: reading, if the format allows it |
| Write a review | Rate a game | web | web | web |
| **Properties** window | Settings per game | own window over core calls, see 4, 5, 6 | part, P5: launch options and DLC stand on the game page, both off | later: the rest |

## 4. Install and files

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| **Install** with choice of folder | Downloads a game | core `InstallApp` | done, P3. Real core: only with one small test app | - |
| **Update** | Loads the new version | core | done, P3, the same | - |
| **Verify integrity of game files** | Checks and repairs | core `StartValidatingApp` | done, P3, the same | - |
| **Uninstall** | Deletes the game | core `UninstallApp` | done, P3, the same | - |
| Licence agreement (**Showing EULA**) | Accept before install or start | own dialog. Core takes texts from app data; storing the answer is not confirmed (P3) | off, P5: gate `PROVEN_ACCEPT`, needs R-1 and G-9. Until then refused: "Accept it in Steam" | now: R-1, then G-9 |
| **Move install folder** | To another drive | core `CanMoveApp`, `MoveApp`, `GetMoveAppProgress`, `CancelMoveApp` [B]. Deletes the source folder [B] | missing | now, with test app |
| **Storage Manager**: folders and free space | Overview | core | part, P3: a list of folders with free space | later |
| Add, **Rename**, **Make Default**, **Repair**, **Remove Library** | Library folders | core `AddLibraryFolder`, `SetLibraryFolderLabel`, `RemoveLibraryFolder` [B]. Shared with stock Steam | missing | later: needs a folder list that is not the owner's |
| **Preload** | Load before release | core, app state [G] | missing | later |
| **Backup game files**, **Restore Game Backup** | Copy on disk | core `BuildBackup`, `RestoreAppFromBackup` [B] | missing | later |
| **Language** of a game | Other language files | core `GetAvailableLanguages`, `SetCurrentLanguage` [B] | missing | later |
| **Game Versions & Betas**, access code | Other version | core `GetNumBetas`, `GetBetaInfo`, `SetActiveBeta`, `CheckBetaPassword` [B]. Can make saves unusable | missing | now: show; change with a warning |
| **DLC** on and off | Installs or removes DLC | core `BIsDlcEnabled`, `SetDlcEnabled` [B] | missing | now |
| **Workshop** page: subscriptions, load order, disable | Mods | core `GetSubscribedItems`, `UnsubscribeItem`, `SetItemsDisabledLocally`, `MoveSubscriptionsLoadOrder` [B] | missing | later. Subscribing: web |
| Loading Workshop items | Downloads mods | core, by itself; P3's brake stops what nobody asked for | missing | now: decide with launching, a game may need them |
| Remove a half-finished install | Cleans up | core; files can stay behind [B, P3] | missing | later |

## 5. Downloads and updates

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| Queue, order, **Pause**, **Resume**, progress | List of downloads | core + own | done, P3. Real core: only with one small test app | - |
| **Limit download speed** | Throttle | core, session only | done, P3, the same | - |
| Hold back unasked updates | Not in Steam | core `SetDownloadingEnabled(0)` | done, P3. Not seen yet with a download that the core began by itself | - |
| **Automatic Updates** per game and in general | Always, at launch, first | core `SetAppAutoUpdateBehavior`, `SetGlobalAppUpdateBehavior` [B]. Shared with stock Steam | missing | later. hushwisp could keep rules of its own |
| **Schedule auto-updates** | Time window | core [B] or own | missing | later |
| **Allow downloads during gameplay** | Background | core [B] or own | missing | later |
| **Download region** | Server | core `SetCellID` [B, that it is this setting: G]. Shared | missing | later |
| **Game File Transfer over Local Network** | From another PC | core `SetPeerContentClientMode` [B] | missing | later |
| **Clear Download Cache** | Repair | none: restarts Steam [B-js] | missing | never. Evidence: the text of the button says that it restarts Steam |
| **Shader Pre-Caching** | Vulkan shaders | core `IClientShader` [B] | missing | later |
| Low disk space notice | Warning | own | part, P3: only before an install | later |

## 6. Launching

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| **Play** | Starts a game | core `LaunchApp`. Proven for one game with Steam's DRM wrapper [L, P0] | off, P5: gate `PROVEN_PLAY`, needs R-1 and G-1 to G-8 | now: the G tests, each with a yes of the owner |
| Steps before a start: update, EULA, **Running install script**, **Synchronizing cloud**, shaders | Steam's order | own, over core calls. Stock's window layer runs them, a direct launch skips them (P0) | off, P5: gate `PROVEN_PLAY`, needs R-1 and G-1 to G-8. Shaders are left out | the same |
| **Cloud saves** | Sync before and after | core `RunAutoCloudOnAppLaunch`, `RunAutoCloudOnAppExit`, `SynchronizeApp` [B]. Never tested | off, P5: gate `PROVEN_PLAY`, needs R-1 and G-1 to G-8. Never tested with a real save | the same. Risk of lost saves |
| **Cloud Conflict**, **Unable to Sync**, **Cloud Out of Date** | Asks which save wins | own dialog; core `GetConflictingFileTimestamps`, `ResolveSyncConflict`, `GetPendingRemoteOperationInfo` [B] | off, P5: says it with both times and changes nothing. The choice is left to Steam, because a wrong one loses a save | later: a choice of our own |
| **Enable Steam Cloud**, per game | Switch | core `SetCloudEnabledForApp`, `SetCloudEnabledForAccount` [B] | missing. A game with its cloud off is respected (off, P5) | later |
| **Launch Options** (text) | Arguments of the user | own field; stored in Steam's config, so that existing ones work | off, P5: reading `PROVEN_READ`, saving `PROVEN_TEXT` (R-1, G-10) | now: R-1, then G-10 |
| Choice of launch option (DX11, launcher, ...) | Several ways to start | core `GetAvailableLaunchOptions` [B] | off, P5: gate `PROVEN_PLAY`, needs R-1 and G-1 to G-8 | the same as **Play** |
| **Stop**, **Force Exit game** | Ends a game | core `ShutdownApp` [B] | off, P5: **Stop** asks the game to close. No forced end, because a save could be cut off | the same as **Play** |
| Other games run: close and launch, launch anyway | Question | own | off, P5: says "Close the running game first". Never two at once | - |
| Account in use elsewhere (**takeover**) | Question | core `BIsOtherSessionPlaying`, `BKickOtherPlayingSession` [B] | off, P5: says it. hushwisp ends no session on another PC | later: kick by click |
| DRM wrapper, tickets | Licence check | core, unmodified [L, P0] | off, comes with **Play** | the same as **Play** |
| Steamworks: stats, achievements, lobbies, networking, inventory | API for games | core serves the game [L for one achievement; the rest G] | off, comes with **Play**. Games that can be played with others go to Steam | the same as **Play** |
| VAC and other anti-cheat | Secured servers | none that is safe to claim. Never tested on purpose (P0) | left out, P5: such a game is refused and handed to Steam | never in hushwisp: hand these games to stock Steam. There is no evidence that it fails; a test could cost an account a ban, so none is made |
| Third-party launchers and keys | EA, Ubisoft, ... | core plus install script [G] | left out, P5: such a start option is refused and handed to Steam | later: test one |
| **Compatibility** (Proton) | Linux games | not used for Windows games on Windows | missing | never. Evidence: the page belongs to other systems [B-js, G] |
| **Start SteamVR** | VR | core `StartSteamVR` [B]; panels need Big Picture | missing | never. Evidence: the VR panel is served by the Big Picture scripts [B, B-js] |
| Timed trial, playtime limits | Remaining time | core `GetTimedTrialStatus`, `EIsParentalPlaytimeBlocked` [B] | part, P5: the core's refusal is shown as text; no display of the time. Off with **Play** | later: display |

## 7. In the game

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| **Steam Overlay** (Shift+Tab): friends, browser, guides, achievements, settings | Panels over the game | none. Loads and takes input, but draws nothing [L, P0]. The renderer waits for frames of Valve's browser [B] | missing | never. See section 13 |
| Overlay notices (achievement, message) | Pop-ups in the game | none, the same. Our own Windows notice outside the game is possible | missing | later: own notice |
| **Overlay Performance Monitor** | FPS, CPU, GPU | none: part of the overlay | missing | never, the same evidence |
| Purchase in a game | Confirms a payment | core `AuthorizeMicroTxn` [B]; the question is an overlay window [B-js] | missing | later: decision of the owner, real money |
| **Take a screenshot** | F12 | core `TriggerScreenshot`, `AddScreenshotToLibrary` [B]; the key and the picture come from the overlay's renderer [G] | missing | later: test whether F12 works without panels |
| **Screenshots** list, caption, delete | Manager | core `GetLocalScreenshot`, `DeleteBatch` [B] | missing | later |
| **Share on Steam** | Upload | core `UploadBatch` [B] | missing | later |
| **Game Recording**: background, clips, timeline | Records games | none: the recorder is in `SteamUI.dll` (`CGameRecordingController`) and its window in the scripts [B, B-js]. The core only holds markers (`IClientTimeline`) | missing | never. See section 13 |
| Voice inside games | Steam voice API | core `IClientAudio` [B] | missing | comes with **Play**; settings later |
| **Steam In-Game Voice Settings** | Microphone | core [B] | missing | later |
| Text filter | Bad words | core `FilterText`, serves the game [B] | missing | comes with **Play** |
| **Game Servers** | Server list | core `BeginGMSQuery`, `GetFavoriteGame` [B], plus queries of our own | missing | later, last |
| **Players** | People played with | core `GetCoplayFriend` [B] | missing | later |

## 8. Friends, chat, voice

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| Friends list with state and game | Who is there | core | done, P4. States need that the user announces one, which is off | O tests of P4 |
| Text chat, history, unread | One to one | core messages | part, P4: reading done; writing off, gate `PROVEN_CHAT` | now: the live test of P4 |
| **Online**, **Invisible**, **Offline** | Own state | core message | off, P4: gate `PROVEN_STATE` | now: the live test of P4 |
| **Away** chosen by hand, do not disturb | Own state | the same | missing | later |
| **Friend Invites**, **Add a Friend**, **Remove as Friend**, **Block All Communication** | Manage people | web. The core has no method for adding in this build [B, P4] | web | web |
| Friend code | Own number | own: it is the account id [G] | missing | later |
| **Add Nickname**, categories, **Favorites** | Own order | core `SetPlayerNickname`, `CreateFriendsGroup` [B]. Changes account data | missing | later |
| **Recent Names**, "last online" | Details | core `GetFriendPersonaNameHistory`, `GetFriendLastLogoffTime` [B] | missing | later |
| Typing notice, emoticons, stickers, pictures, reactions | Rich chat | web; shown as text in P4 | web | web |
| **Group Chats**, roles, moderation | Rooms | web: about 50 more server methods (P4) | web | web |
| **Start Voice Chat**, voice channels | Talk | web: uses the browser's `getUserMedia` and WebRTC [B-js] | web | web, only while that window is open |
| **Invite to Play**, **Join Game** | Into the friend's game | core `InviteUserToGame` [B]; joining is a launch with arguments | missing | later, after **Play** |
| **Watch Game** | Spectate | launch with arguments | missing | later |
| **Send a Trade Offer** | Trade | web | web | web |
| Community groups, events | Groups | web | web | web |

## 9. Notifications and tray

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| Message, friend request | Notice | own balloon | done, P4 | - |
| Trade, gift, comment, item, wishlist | Bell with a list | core only says that there is news; list on the web | part, P4: a dot at **Steam news** | web |
| **When a friend comes online**, joins a game | Notice | own, from friends data | missing | later, off by default |
| **When I unlock an achievement** | Notice | own, from a callback of the core [G] | missing | later, after **Play** |
| Download finished | Notice | own | done, P5. Proven with the mock | - |
| Sounds, choice per kind, toasts with buttons | Settings | own; toasts need an app registration (P4) | missing | later |
| **Special Offers**, announcements | Advertising window | web | web | web |
| Tray icon: open, quit | Basics | own [L] | done, P1 | - |
| Tray menu: **Store**, **Library**, **Community**, **Friends**, **Settings**, ... | Doors | own | done, P5: Open, Games, Friends, Downloads, Store, Resume, Quit | - |
| Tray menu: recent games | Quick start | own | left out, P5: the menu names no games | later, after **Play** |
| Tray menu: **Online**, **Away**, **Invisible**, **Offline** | Own state | core message, P4 | missing | later, after O-1 |
| Jump list of the taskbar | The same at the taskbar icon [B] | own | missing | later |

## 10. Store, community, market

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| **Store**, search, cart, payment | Buying | web | done, P4 | - |
| **Wishlist**, **Discovery Queue**, **Charts**, **News** | Store pages | web | web | web |
| **Community**, **Discussions**, **Activity**, **Profile**, **Badges** | Community pages | web | done, P4 | - |
| **Workshop**, subscribe | Mods | web | done, P4 | - |
| **Market** | Buying and selling items | web | done, P4 | - |
| **Inventory** | Items | web | done, P5: button in the tab Store. Not tried with the real page | - |
| Confirming trades and sales | Second factor | Steam's phone app | missing | never. Evidence: the confirmation belongs to the phone, which is its purpose |
| **Steam Support** | Help | web | done, P4 | - |
| **Install** button on a store page | `steam://install` | own: opens our game page | done, P4: opens our page of the game | - |
| Auto sign-in on Steam pages | No second sign-in | core could give a web token [B]; refused in P4 for safety | left out, P4 | never. Evidence: decision in P4, rule 5 |

## 11. Controllers, Big Picture, Remote Play, broadcasts

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| **Steam Input** with a saved layout | Any controller in any game | the core holds the layouts (`IClientControllerSerialized`) [B]; that it applies them in our host is [G] | missing. The page says that there are no Steam controller layouts | test after **Play** |
| **Enable Steam Input**, **Disable Steam Input** per game | Switch | core, setting `UseSteamControllerConfig` [B] | missing | later |
| Choose a layout | Official, community, own | core `GetConfigForAppAndController`, `SetSelectedConfigForApp` [B]; list is a server query | missing | later |
| **Controller Configurator** | Edit every button | the calls are in the core (156 methods) [B], the editor only in the scripts | missing | never as a copy. Evidence: more than 2,000 texts in the scripts belong to controllers, most of them to this editor. Layouts made in stock Steam stay usable [G] |
| Calibration, rumble, light, firmware | Device settings | core [B] | missing | later: rumble and light. Firmware never: a mistake can break the device |
| Battery and connection notices | Notice | core `GetControllerStatusEvent` [B] | missing | later |
| Use hushwisp with a controller | Couch use | own | missing | later |
| **Big Picture Mode** | Full-screen window | none: written only in the scripts, needs the `SteamClient` object of `SteamUI.dll` [B-js] | missing | never. See section 13 |
| On-screen keyboard for games | `ShowGamepadTextInput` | none: the keyboard is part of the scripts [B-js] | missing | never, the same evidence |
| Remote Play: stream **from** another PC | This PC shows | core `StartStream`; the player is a program of its own, `streaming_client.exe` [B] | missing | later: the only part that looks possible |
| Remote Play: stream **to** another device | This PC plays | none: video stages (`CGameStreamVideoStageNVENC`) are in `SteamUI.dll` [B] | missing | never. See section 13 |
| **Remote Play Together** | Friends join by stream | the same | missing | never, the same evidence |
| Remote install on another PC | Control | core `SendInstallRemoteApp` [B] | missing | later, last |
| **Broadcasts**: send | Live video | none: encoder in `SteamUI.dll` [B, G]; core only holds the session (`BeginBroadcastSession`) | missing | never. See section 13 |
| **Broadcasts**: watch | Live video of others | web | web | web |

## 12. Family, links and settings

| Feature | What it does | Layer and reason | State | Proposal |
|---|---|---|---|---|
| Playing a family member's game | Borrow | core `GetSharedAppLockInfo` [B], launch decides | off, P5: text when it is in use (code 33). Comes with **Play** | the same as **Play** |
| **Change preferred copy** | Which copy | core `SetPreferredLender` [B] | missing | later |
| **Manage your Steam Family**, invitations, purchase requests | Family | web | web | web |
| **Family View** (PIN), blocked games | Child lock | core `BIsParentalLockLocked`, `BIsAppBlocked`, `UnlockParentalLock` [B] | missing: nothing looks at it before a start; the core may refuse one, which is shown as text | before `PROVEN_PLAY` opens: respect it. PIN entry later |
| **Allow for** / **Deny for** a child | Per game | a server message [G] | web | web |
| `steam://rungameid`, `run`, `launch` | Starts from links and desktop icons | own, only as an argument of hushwisp | part, P5: **Start in Steam** uses it to hand a game over. Off, gate `PROVEN_HANDOVER`, needs R-3. No argument of hushwisp | now: R-3. Own shortcuts after **Play** |
| `steam://install`, `store`, `openurl`, `open/friends`, ... | Doors | own | part, P4: inside the web window | later: also as an argument |
| Being the program for `steam:` in Windows | All links to hushwisp | own, but the entry belongs to Steam (`RegisterSteamProtocolHandler` [B]) | missing | never. Evidence: rule of this repo, no change to Steam's registry keys |
| Settings page of hushwisp | One place | own | done, P6: updates, notices, start with Windows | - |
| Settings that belong to an area above: **Downloads**, **Storage**, **Cloud**, **In Game**, **Friends & Chat**, **Voice**, **Remote Play**, **Controller**, **Notifications** | Pages | as in their area | missing | later: each with its feature |
| **Interface**: start page, scaling, **Library**: low bandwidth, icons, size | Look | own | missing; Windows scaling and theme are followed, P2 | later |
| **Accessibility**: contrast, less motion, text size | Help | own | part, P2: screen reader labels | later: text size |
| **Store** settings: mature content, exclusions, platforms | Store | web: the page only has buttons that lead elsewhere [B-js, G] | web | web |
| Web browser: smooth scrolling, GPU, delete data | Browser | own: P4 deletes the data on close | part, P4: data are deleted on close or kept, as the user chooses | later: the rest |
| **Taskbar Preferences** | Tray menu entries | own | missing | later |
| **System Information**, **System Report** | Support | own or web | missing | later: only what a bug report needs |
| **Console** | Developer | none needed | missing | never. Evidence: can change anything in the core without a check |

## 13. What does not work without Valve's browser interface

`SteamUI.dll` starts Valve's browser (`BStartMasterCEFProcess` [B]) and gives its pages the object `SteamClient` [B-js]. Loading it
would bring back what hushwisp exists to avoid: 419 MB for the browser alone [L, P0], against a budget of 100 MB. These live there:

| Feature | Evidence | Way out |
|---|---|---|
| Overlay with everything in it: browser, guides, notes, FPS display | Drew nothing [L, P0]; texts "wait for CEF frame" in `GameOverlayRenderer64.dll` [B] | Stock Steam. An overlay of our own would mean getting into games, which the rules exclude |
| Big Picture, on-screen keyboard, VR panel | Only in the scripts [B-js] | Stock Steam |
| Game Recording and clips | `CGameRecordingController` and its jobs in `SteamUI.dll`, no recorder method in the core [B] | Windows or driver recorder |
| Host for Remote Play, Remote Play Together | Video stages in `SteamUI.dll` [B] | Stock Steam |
| Sending a broadcast | The same video part [B, G] | Stock Steam or another program |
| Controller editor | Only in the scripts [B-js] | Edit in stock Steam |

Voice and group chats need *a* browser, not Valve's: Steam's web chat in our web view does them.

**Not proven impossible.** The evidence is names in files plus one failed overlay test. A user who needs one of these quits hushwisp
and opens Steam; the hand-over takes about a second [L-7].
