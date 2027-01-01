//! Static rules for the four shipped programs and the download. The files are read, never loaded or run.

use crate::host::{HOST_EXE, SETUP_EXE, UI_EXE, WEB_EXE};

const DYNAMIC_BASE: u16 = 0x40;
const HIGH_ENTROPY_VA: u16 = 0x20;
const NX_COMPAT: u16 = 0x100;
/// LOAD_LIBRARY_SEARCH_SYSTEM32, set by /DEPENDENTLOADFLAG.
const SYSTEM32_ONLY: u16 = 0x800;

/// Memory tricks, and Valve's methods that no part of hushwisp may ever look up. The methods are the
/// lists "Never resolved" of the specs: section 6.2 (Phase 2), 4.1 (Phase 3), 5.1 (Phase 4) and 10
/// (Phase 5).
const FORBIDDEN: [&str; 78] = [
    "EmptyWorkingSet",
    "SetProcessWorkingSetSize",
    // Only used by the `attended` build, so this also keeps that one out of the package.
    "BHasCachedCredentials",
    // The same for the window, which writes this to its log.
    "ui.attended",
    "GetAppStateInfo",
    "RequestAppInfoUpdate",
    "SetLoginInformation",
    "GetCachedJWT",
    "DestroyCachedCredentials",
    "InvalidateCredentials",
    "GetAppDataSection",
    "VerifyApp",
    "SetAppConfigValue",
    "MoveApp",
    "RemoveLibraryFolder",
    "AddLibraryFolder",
    "ForceInstallDirOverride",
    "SetDebugInstallDir",
    "MarkContentCorrupt",
    "BuildBackup",
    "BuildInstaller",
    "RestoreAppFromBackup",
    "SetAppAutoUpdateBehavior",
    "SetGlobalAppUpdateBehavior",
    "SetAppDownloadQueueIndex",
    "SetActiveBeta",
    "SetDlcEnabled",
    "SetLocalAppConfig",
    "BGetLibraryFolderInfo",
    "InitiateConnection",
    "SendMessageAndAwaitResponse",
    "RegisterEMsgHandler",
    "SetPersonaName",
    "SetPersonaState",
    "GetPersonaState",
    "SendMsgToFriend",
    "ReplyToFriendMessage",
    "SetListenForFriendsMessages",
    "RequestFriendMessageHistory",
    "ClearChatHistory",
    "SetIgnoreFriend",
    "HideFriend",
    "SetPlayerNickname",
    "CreateFriendsGroup",
    "DeleteFriendsGroup",
    "RenameFriendsGroup",
    "AddFriendToGroup",
    "RemoveFriendFromGroup",
    "InviteUserToGame",
    "InviteFriendToClan",
    "InviteUserToChatRoom",
    "RequestTrade",
    "TradeResponse",
    "CancelTradeRequest",
    "JoinChatRoom",
    "JoinClanChatRoom",
    "SendChatMsg",
    "SendClanChatMessage",
    "SetRichPresence",
    "SetPlayedWith",
    "SetCommunityPreference",
    "VoiceCall",
    "ActivateGameOverlay",
    "GetSmallFriendAvatar",
    "GetMediumFriendAvatar",
    "GetLargeFriendAvatar",
    "RequestUserInformation",
    "RequestWebAuthToken",
    "GetCurrentWebAuthToken",
    "SetClientCommandLine",
    "SetAchievement",
    "ClearAchievement",
    "StoreStats",
    "ResetAllStats",
    "IndicateAchievementProgress",
    "UploadLeaderboardScore",
    "CheckBetaPassword",
    "SetAccountNameForCachedCredentialLogin",
];

/// Valve's methods for downloads, friends, chat and games: table 4.1 of the Phase 3 spec, 5.1 of
/// Phase 4, 4.1 and 10 of Phase 5. Only the host has the core. `SendMessage` is missing, because functions of Windows begin
/// like that, too. The connection that it needs is here.
const HOST_ONLY: [&str; 48] = [
    "SetDownloadingEnabled",
    "GetDownloadingAppID",
    "InstallApp",
    "ChangeAppDownloadQueuePlacement",
    "StartValidatingApp",
    "UninstallApp",
    "SetDownloadThrottleRateKbps",
    "GetDownloadThrottleRateKbps",
    "GetUpdateInfo",
    "GetDownloadStats",
    "GetAppContentInfo",
    "GetAppInstallDir",
    "GetNumLibraryFolders",
    "GetLibraryFolderPath",
    "BIsLibraryFolderMounted",
    "GetFriendArray",
    "GetFriendRelationship",
    "GetFriendPersonaState",
    "GetFriendPersonaName",
    "GetPlayerNickname",
    "GetFriendGamePlayed",
    "GetFriendAvatarHash",
    "AllocateSharedConnection",
    "ReleaseSharedConnection",
    "RegisterServiceMethodHandler",
    "BPopReceivedMessage",
    "SendMethod",
    "GetMethodResponseInfo",
    "GetMethodResponseData",
    "ReleaseMethod",
    "SendNotification",
    "FriendMessages.",
    "LaunchApp",
    "ShutdownApp",
    "RunInstallScript",
    "IsInstallScriptRunning",
    "RequestCustomBinaries",
    "BUpdateAppOwnershipTicket",
    "BIsOtherSessionPlaying",
    "GetAvailableLaunchOptions",
    "SynchronizeApp",
    "GetRemoteStorageSyncState",
    "GetLastKnownSyncState",
    "IsAppSyncInProgress",
    "GetConflictingFileTimestamps",
    "GetAchievementDisplayAttribute",
    "BGetDLCDataByIndex",
    "IsAppDlcInstalled",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Host,
    Window,
    Web,
    Setup,
    /// The setup with all programs inside, as it is loaded from the release page.
    Download,
}

impl Program {
    /// `None` for a name that is none of ours. No rules would be known for it.
    pub fn of(file_name: &str) -> Option<Program> {
        let known = [
            (HOST_EXE, Program::Host),
            (UI_EXE, Program::Window),
            (WEB_EXE, Program::Web),
            (SETUP_EXE, Program::Setup),
        ];
        // Like hushwisp-0.6.0-setup.exe.
        let name = file_name.to_ascii_lowercase();
        let version = name.strip_prefix("hushwisp-");
        let version = version.and_then(|rest| rest.strip_suffix("-setup.exe"));
        let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if version.is_some_and(|v| v.split('.').count() == 3 && v.split('.').all(number)) {
            return Some(Program::Download);
        }
        known
            .into_iter()
            .find(|(name, _)| file_name.eq_ignore_ascii_case(name))
            .map(|(_, program)| program)
    }

    fn forbidden(self) -> impl Iterator<Item = &'static str> {
        let more: &[&str] = match self {
            Program::Host | Program::Download => &[],
            Program::Window | Program::Web | Program::Setup => &HOST_ONLY,
        };
        let interface: &[&str] = match self {
            Program::Setup => &INTERFACE,
            _ => &[],
        };
        FORBIDDEN.iter().chain(more).chain(interface).copied()
    }
}

/// How Valve's core is opened. The setup has nothing to do with it.
const INTERFACE: [&str; 2] = ["CLIENTENGINE_INTERFACE", "CreateInterface"];

/// Names of keyboard keys in the window library. They only look like Valve's LaunchApp.
const KEY_NAMES: [&str; 4] = [
    "LaunchApp1",
    "LaunchApp2",
    "LaunchApplication1",
    "LaunchApplication2",
];

struct Pe<'a> {
    b: &'a [u8],
    /// Start of the optional header.
    opt: usize,
    /// (virtual address, size, file offset) of each section.
    sections: Vec<(usize, usize, usize)>,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize)
}

impl<'a> Pe<'a> {
    /// `None` if this is not an x64 PE file.
    fn parse(b: &'a [u8]) -> Option<Self> {
        let pe = u32_at(b, 0x3C)?;
        if b.get(..2)? != b"MZ" || b.get(pe..pe + 4)? != b"PE\0\0" || u16_at(b, pe + 4)? != 0x8664 {
            return None;
        }
        let opt = pe + 24;
        if u16_at(b, opt)? != 0x20B {
            return None;
        }
        let table = opt + u16_at(b, pe + 20)? as usize;
        let mut sections = Vec::new();
        for i in 0..u16_at(b, pe + 6)? as usize {
            let s = table + i * 40;
            sections.push((u32_at(b, s + 12)?, u32_at(b, s + 16)?, u32_at(b, s + 20)?));
        }
        Some(Pe { b, opt, sections })
    }

    fn offset(&self, rva: usize) -> Option<usize> {
        self.sections
            .iter()
            .find(|&&(va, size, _)| rva >= va && rva < va + size)
            .map(|&(va, _, raw)| raw + rva - va)
    }

    /// File offset of a data directory, or `None` if the file has none.
    fn directory(&self, index: usize) -> Option<usize> {
        if index >= u32_at(self.b, self.opt + 108)? {
            return None;
        }
        match u32_at(self.b, self.opt + 112 + index * 8)? {
            0 => None,
            rva => self.offset(rva),
        }
    }

    fn text(&self, rva: usize) -> Option<String> {
        let rest = self.b.get(self.offset(rva)?..)?;
        let end = rest.iter().position(|&c| c == 0)?;
        Some(String::from_utf8_lossy(&rest[..end]).into_owned())
    }

    /// DLL names of the normal and the delayed imports. `None` if a table is damaged.
    fn imports(&self) -> Option<Vec<String>> {
        let mut names = Vec::new();
        for (index, entry_size, name_at) in [(1, 20, 12), (13, 32, 4)] {
            let Some(mut entry) = self.directory(index) else {
                continue;
            };
            loop {
                match u32_at(self.b, entry + name_at)? {
                    0 => break,
                    rva => names.push(self.text(rva)?),
                }
                entry += entry_size;
            }
        }
        Some(names)
    }
}

/// Every broken rule as one readable line. `in_system32` tells whether Windows ships a DLL.
pub fn check(b: &[u8], program: Program, in_system32: &dyn Fn(&str) -> bool) -> Vec<String> {
    let Some(pe) = Pe::parse(b) else {
        return vec!["not an x64 program".into()];
    };
    let mut broken = Vec::new();
    if u16_at(b, pe.opt + 68) != Some(2) {
        broken.push("not a GUI program".into());
    }
    let flags = u16_at(b, pe.opt + 70).unwrap_or(0);
    for (flag, name) in [
        (DYNAMIC_BASE, "ASLR"),
        (HIGH_ENTROPY_VA, "high-entropy VA"),
        (NX_COMPAT, "DEP"),
    ] {
        if flags & flag == 0 {
            broken.push(format!("{name} is off"));
        }
    }
    let load_flags = pe.directory(10).and_then(|o| u16_at(b, o + 0x4E));
    if load_flags != Some(SYSTEM32_ONLY) {
        broken.push("DependentLoadFlags is not 0x800".into());
    }
    match pe.imports() {
        None => broken.push("the import table is damaged".into()),
        Some(names) => {
            for name in names {
                if let Some(why) = bad_import(&name.to_ascii_lowercase(), in_system32) {
                    broken.push(format!("import {name}: {why}"));
                }
            }
        }
    }
    for text in program.forbidden() {
        if contains_text(b, text) {
            broken.push(format!("contains the text {text}"));
        }
    }
    broken
}

fn bad_import(name: &str, in_system32: &dyn Fn(&str) -> bool) -> Option<&'static str> {
    let starts = |list: &[&str]| list.iter().any(|p| name.starts_with(p));
    if starts(&["vcruntime", "msvcp"]) {
        Some("the C runtime must be linked statically")
    } else if starts(&["webview2loader"]) {
        Some("the loader of the browser part must be linked statically")
    } else if starts(&["steam", "tier0", "vstdlib", "gameoverlay"]) {
        Some("Valve files are never imported")
    } else if starts(&["api-ms-", "ext-ms-"]) || in_system32(name) {
        None
    } else {
        Some("not part of Windows")
    }
}

/// Looks for the text as ASCII and as UTF-16, but not inside one of `KEY_NAMES`.
fn contains_text(b: &[u8], text: &str) -> bool {
    let narrow = |s: &str| s.as_bytes().to_vec();
    let wide = |s: &str| s.bytes().flat_map(|c| [c, 0]).collect::<Vec<u8>>();
    let hit = |encode: &dyn Fn(&str) -> Vec<u8>| {
        let needle = encode(text);
        let harmless = KEY_NAMES.map(encode);
        b.windows(needle.len())
            .enumerate()
            .any(|(at, w)| w == needle && !harmless.iter().any(|name| b[at..].starts_with(name)))
    };
    hit(&narrow) || hit(&wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RVA: usize = 0x1000;
    const RAW: usize = 0x400;

    fn put(b: &mut [u8], o: usize, v: &[u8]) {
        b[o..o + v.len()].copy_from_slice(v);
    }

    fn put32(b: &mut [u8], o: usize, v: usize) {
        put(b, o, &(v as u32).to_le_bytes());
    }

    /// A small file that keeps every rule and imports the given DLLs.
    fn fixture(imports: &[&str], delayed: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8; 0x1400];
        put(&mut b, 0, b"MZ");
        put32(&mut b, 0x3C, 0x80);
        put(&mut b, 0x80, b"PE\0\0");
        put(&mut b, 0x84, &0x8664u16.to_le_bytes());
        put(&mut b, 0x86, &1u16.to_le_bytes());
        put(&mut b, 0x94, &240u16.to_le_bytes());
        let opt = 0x98;
        put(&mut b, opt, &0x20Bu16.to_le_bytes());
        put(&mut b, opt + 68, &2u16.to_le_bytes());
        put(&mut b, opt + 70, &0x160u16.to_le_bytes());
        put32(&mut b, opt + 108, 16);
        let section = opt + 240;
        put32(&mut b, section + 12, RVA);
        put32(&mut b, section + 16, 0x1000);
        put32(&mut b, section + 20, RAW);

        put32(&mut b, opt + 112 + 10 * 8, RVA); // load config
        put(&mut b, RAW + 0x4E, &0x800u16.to_le_bytes());
        let mut name_at = 0x800;
        for (dir, table, size, field, names) in
            [(1, 0x200, 20, 12, imports), (13, 0x400, 32, 4, delayed)]
        {
            if names.is_empty() {
                continue;
            }
            put32(&mut b, opt + 112 + dir * 8, RVA + table);
            for (i, name) in names.iter().enumerate() {
                put32(&mut b, RAW + table + i * size + field, RVA + name_at);
                put(&mut b, RAW + name_at, name.as_bytes());
                name_at += name.len() + 1;
            }
        }
        b
    }

    fn windows_has(name: &str) -> bool {
        matches!(name, "kernel32.dll" | "user32.dll" | "steam_api64.dll")
    }

    fn problems(b: &[u8]) -> Vec<String> {
        check(b, Program::Window, &windows_has)
    }

    #[test]
    fn good_file_passes() {
        let b = fixture(
            &["KERNEL32.dll", "api-ms-win-core-synch-l1-2-0.dll"],
            &["USER32.dll"],
        );
        assert_eq!(problems(&b), Vec::<String>::new());
    }

    #[test]
    fn wrong_kind_of_file() {
        assert_eq!(problems(b"MZ"), ["not an x64 program"]);
        let mut x86 = fixture(&[], &[]);
        put(&mut x86, 0x84, &0x14Cu16.to_le_bytes());
        assert_eq!(problems(&x86), ["not an x64 program"]);
        let mut console = fixture(&[], &[]);
        put(&mut console, 0x98 + 68, &3u16.to_le_bytes());
        assert_eq!(problems(&console), ["not a GUI program"]);
    }

    #[test]
    fn missing_hardening() {
        for (flags, text) in [
            (0x120u16, "ASLR is off"),
            (0x140, "high-entropy VA is off"),
            (0x060, "DEP is off"),
        ] {
            let mut b = fixture(&[], &[]);
            put(&mut b, 0x98 + 70, &flags.to_le_bytes());
            assert_eq!(problems(&b), [text]);
        }
        let mut b = fixture(&[], &[]);
        put(&mut b, RAW + 0x4E, &[0, 0]);
        assert_eq!(problems(&b), ["DependentLoadFlags is not 0x800"]);
        let mut b = fixture(&[], &[]);
        put32(&mut b, 0x98 + 112 + 80, 0);
        assert_eq!(problems(&b), ["DependentLoadFlags is not 0x800"]);
    }

    #[test]
    fn forbidden_imports() {
        for (name, why) in [
            (
                "VCRUNTIME140.dll",
                "the C runtime must be linked statically",
            ),
            ("MSVCP140.dll", "the C runtime must be linked statically"),
            (
                "WebView2Loader.dll",
                "the loader of the browser part must be linked statically",
            ),
            ("steam_api64.dll", "Valve files are never imported"),
            ("tier0_s64.dll", "Valve files are never imported"),
            ("other.dll", "not part of Windows"),
        ] {
            let expected = [format!("import {name}: {why}")];
            assert_eq!(problems(&fixture(&[name], &[])), expected);
            assert_eq!(problems(&fixture(&[], &[name])), expected);
        }
    }

    #[test]
    fn damaged_import_table() {
        let mut b = fixture(&["KERNEL32.dll"], &[]);
        put32(&mut b, RAW + 0x200 + 12, 0x00FF_0000);
        assert_eq!(problems(&b), ["the import table is damaged"]);
    }

    #[test]
    fn forbidden_text_in_both_encodings() {
        for text in FORBIDDEN.into_iter().chain(HOST_ONLY) {
            let wide: Vec<u8> = text.bytes().flat_map(|c| [c, 0]).collect();
            for bytes in [text.as_bytes(), &wide] {
                let mut b = fixture(&[], &[]);
                put(&mut b, RAW + 0xE00, bytes);
                let found = [format!("contains the text {text}")];
                assert_eq!(problems(&b), found);
                assert_eq!(check(&b, Program::Web, &windows_has), found);
                let in_host = check(&b, Program::Host, &windows_has);
                if HOST_ONLY.contains(&text) {
                    assert_eq!(in_host, Vec::<String>::new());
                } else {
                    assert_eq!(in_host, found);
                }
            }
        }
    }

    #[test]
    fn each_program_has_its_rules_and_no_other_has_any() {
        for (name, program) in [
            ("hushwisp.exe", Program::Host),
            ("Hushwisp.EXE", Program::Host),
            ("hushwisp-ui.exe", Program::Window),
            ("hushwisp-web.exe", Program::Web),
            ("hushwisp-setup.exe", Program::Setup),
            ("hushwisp-0.6.0-setup.exe", Program::Download),
        ] {
            assert_eq!(Program::of(name), Some(program));
        }
        for other in [
            "hushwisp-bench.exe",
            "hushwisp",
            "hushwisp-web.exe.bak",
            "hushwisp-0.6-setup.exe",
            "",
        ] {
            assert_eq!(Program::of(other), None);
        }
    }

    #[test]
    fn the_setup_knows_nothing_of_the_core() {
        for text in INTERFACE {
            let mut b = fixture(&[], &[]);
            put(&mut b, RAW + 0xE00, text.as_bytes());
            let found = [format!("contains the text {text}")];
            assert_eq!(check(&b, Program::Setup, &windows_has), found);
            // The download has the host inside.
            assert!(check(&b, Program::Download, &windows_has).is_empty());
        }
    }

    /// A function of Windows with the name of one of Valve's.
    #[test]
    fn send_message_is_no_finding() {
        let mut b = fixture(&[], &[]);
        put(&mut b, RAW + 0xE00, b"SendMessageW");
        assert_eq!(problems(&b), Vec::<String>::new());
    }

    #[test]
    fn key_names_are_not_the_launch_call() {
        let mut b = fixture(&[], &[]);
        put(
            &mut b,
            RAW + 0xD00,
            b"LaunchApp1LaunchApp2LaunchApplication1",
        );
        assert_eq!(problems(&b), Vec::<String>::new());
        put(&mut b, RAW + 0xE00, b"LaunchAppWithId");
        assert_eq!(problems(&b), ["contains the text LaunchApp"]);
    }
}
