//! The real program with a small host made of two pipes. It uses a made-up instance name and a
//! data folder of its own, so it touches neither a running hushwisp nor its files, and it never
//! uses the network.

use std::fs;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use hushwisp_ipc::{
    read_ui, write_host, Act, AppInfo, AuthView, ByeReason, CoreState, Downloads, Entry, Folder,
    FriendList, FriendRow, HostMsg, Kind, Line, LineKind, LoadBuilder, Logon, Mood, Note, Part,
    Presence, Reach, Relation, Row, Run, Secret, Show, Shown, Snapshot, Social, SocialReach, Stage,
    Step, Trust, UiMsg, Why, BUILD_ID, CHAT_COMPLETE, CHAT_RESET, LIMIT_OF_STEAM, MAY_ANNOUNCE,
    MAY_SAY, PROTO,
};

struct Window {
    child: Child,
    to: Option<ChildStdin>,
    from: ChildStdout,
    folder: PathBuf,
}

impl Window {
    fn start(name: &str, build: u64) -> Self {
        let id = format!("ui{}{name}", std::process::id());
        let folder = std::env::temp_dir().join(format!("hushwisp-{id}"));
        fs::create_dir_all(&folder).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_hushwisp-ui"))
            .args(["--link", &format!("--instance=mock-{id}")])
            .env("LOCALAPPDATA", &folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut window = Window {
            to: child.stdin.take(),
            from: child.stdout.take().unwrap(),
            child,
            folder,
        };
        window.send(&HostMsg::Hello {
            proto: PROTO,
            build,
            mock: true,
        });
        let hello = UiMsg::Hello {
            proto: PROTO,
            build: BUILD_ID,
        };
        assert!(window.receive() == hello);
        window
    }

    fn send(&mut self, msg: &HostMsg) {
        write_host(self.to.as_mut().unwrap(), msg).unwrap();
    }

    fn receive(&mut self) -> UiMsg {
        read_ui(&mut self.from).unwrap().expect("window is gone")
    }

    fn ready(&mut self, logon: Logon, stage: Stage, account: &str) {
        self.send(&HostMsg::State(Snapshot {
            state: CoreState::Ready,
            trust: Trust::Tested,
            logon,
            ..Snapshot::START
        }));
        self.send(&HostMsg::Auth(AuthView {
            attempt: 0,
            stage,
            note: Note::None,
            code: 0,
            ways: 0,
            seen: false,
            expires_days: -1,
            url: String::new(),
            hint: String::new(),
            account: account.to_owned(),
        }));
    }

    fn exit_code(&mut self) -> Option<i32> {
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the window does not end");
    }

    /// Everything in its log files.
    fn log(&self) -> String {
        let instance = fs::read_dir(self.folder.join("hushwisp")).unwrap().next();
        let logs = instance.unwrap().unwrap().path().join("logs");
        fs::read_to_string(logs.join("ui.log")).unwrap()
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn the_version_ends_at_once() {
    let version = Command::new(env!("CARGO_BIN_EXE_hushwisp-ui"))
        .arg("--version")
        .status();
    assert!(version.unwrap().success());
}

#[test]
fn another_build_ends_the_window() {
    let mut window = Window::start("build", BUILD_ID ^ 1);
    assert_eq!(window.exit_code(), Some(4));
}

#[test]
fn a_malformed_message_ends_the_window() {
    let mut window = Window::start("broken", BUILD_ID);
    // The end of a library that never began.
    window.send(&HostMsg::LibEnd {
        count: 0,
        unknown: 0,
        utc_offset_min: 0,
    });
    assert_eq!(window.exit_code(), Some(4));
}

#[test]
fn a_session_leaves_nothing_private_in_the_log() {
    let mut window = Window::start("session", BUILD_ID);
    window.ready(Logon::In, Stage::In, "marker_account");
    let mut load = LoadBuilder::new();
    for id in 1..500 {
        assert!(load.push(&Row {
            id: 77_000_000 + id,
            kind: Kind::Game,
            flags: 0,
            minutes: 0,
            last_played: 0,
            art_time: 1,
            name: "Marker Game",
            art: "marker.jpg",
        }));
    }
    let to = window.to.as_mut().unwrap();
    load.finish(0, 0).write_to(to).unwrap();
    window.send(&HostMsg::Folders(vec![Folder {
        index: 0,
        usable: true,
        free: 88_123_456_789,
        total: 88_123_456_789,
        path: r"X:\Marker Folder".to_owned(),
    }]));
    window.send(&HostMsg::App(AppInfo {
        id: 77_000_001,
        flags: 0,
        can: 0,
        why: Why::None,
        needed: 88_123_456_789,
        on_disk: 88_123_456_789,
        path: r"X:\Marker Folder\Marker Game".to_owned(),
    }));
    window.send(&HostMsg::Downloads(Downloads {
        reach: Reach::Change,
        run: Run::Running,
        held: false,
        rate: 88_123_456,
        limit_kbps: LIMIT_OF_STEAM,
        entries: vec![Entry {
            id: 77_000_001,
            act: Act::Install,
            step: Step::Running,
            part: Part::Download,
            why: Why::None,
            code: 0,
            done: 88_123_456,
            total: 88_123_456_789,
        }],
    }));
    // Time to draw and to look for covers.
    std::thread::sleep(Duration::from_secs(1));

    window.send(&HostMsg::Social(Social {
        reach: SocialReach::Full,
        can: MAY_ANNOUNCE | MAY_SAY,
        own: Presence::Online,
        shown: Shown::Online,
        ..Social::START
    }));
    let friend = FriendRow {
        id: 77_000_123,
        relation: Relation::Friend,
        mood: Mood::Online,
        app: 0,
        avatar: [0xab; 20],
        name: "Marker Friend",
        nick: "Marker Nick",
        game: "Marker Play",
    };
    let mut list = FriendList::new();
    assert!(list.push(&friend));
    list.finish().write_to(window.to.as_mut().unwrap()).unwrap();
    window.send(&HostMsg::Unread(vec![(friend.id, 321)]));
    window.send(&HostMsg::Show(Show::Chat(friend.id)));
    let line = Line {
        time: 1_000,
        ordinal: 0,
        from_me: false,
        kind: LineKind::Text,
        goes_on: false,
        text: Secret::from_vec(b"marker message".to_vec()),
    };
    window.send(&HostMsg::Chat {
        friend: friend.id,
        flags: CHAT_RESET | CHAT_COMPLETE,
        lines: vec![line],
    });
    // The user has opened it, so it counts as seen.
    while window.receive() != (UiMsg::Seen { friend: friend.id }) {}
    // The same for the pictures of friends.
    std::thread::sleep(Duration::from_secs(1));
    window.send(&HostMsg::Bye(ByeReason::Refresh));
    assert_eq!(window.exit_code(), Some(0));
    // Only the log. Nothing about a friend gets to the disk.
    let instance = fs::read_dir(window.folder.join("hushwisp")).unwrap().next();
    let instance = instance.unwrap().unwrap().path();
    let names: Vec<_> = fs::read_dir(instance)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["logs"]);

    let log = window.log();
    assert!(log.contains("cover.stats loaded=0"), "{log}");
    assert!(log.contains("ui.end code=0"), "{log}");
    let lower = log.to_lowercase();
    for private in ["marker", "77000", "499", "88123", "abab", ":\\"] {
        assert!(!lower.contains(private), "{private} in {log}");
    }
}

/// Reads the window through UI Automation, as any other program of the user can.
///
/// Sets the password in two ways: one key as Windows sends it, then the whole text as a password
/// manager does. After each step it prints every name and value in the window.
const READ_WINDOW: &str = r#"
param([int]$Id)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -Namespace T -Name W -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr w, uint m, IntPtr a, IntPtr b);'
$A = [Windows.Automation.AutomationElement]
$all = [Windows.Automation.Condition]::TrueCondition
function Get-Window {
    $byProcess = New-Object Windows.Automation.PropertyCondition $A::ProcessIdProperty, $Id
    $A::RootElement.FindFirst('Children', $byProcess)
}
function Get-Field {
    $byName = New-Object Windows.Automation.PropertyCondition $A::NameProperty, 'Password'
    foreach ($e in (Get-Window).FindAll('Descendants', $byName)) {
        if ($e.Current.ControlType.ProgrammaticName -eq 'ControlType.Edit') { return $e }
    }
}
function Wait-For([scriptblock]$Test) {
    for ($i = 0; $i -lt 100; $i++) {
        $found = & $Test
        if ($found) { return $found }
        Start-Sleep -Milliseconds 100
    }
    throw 'timeout'
}
function Get-Value($Element) {
    $p = $null
    if ($Element.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$p)) { $p.Current.Value }
}
function Write-All([string]$Step) {
    foreach ($e in (Get-Window).FindAll('Subtree', $all)) {
        $p = $null
        $text = ''
        if ($e.TryGetCurrentPattern([Windows.Automation.TextPattern]::Pattern, [ref]$p)) { $text = $p.DocumentRange.GetText(-1) }
        foreach ($value in $e.Current.Name, $e.Current.HelpText, (Get-Value $e), $text) {
            if ($value) { '{0}|{1}' -f $Step, ($value -replace [char]0x25CF, '*') }
        }
    }
}
$field = Wait-For { if (Get-Window) { Get-Field } }
"password|$($field.Current.IsPassword)"
$field.SetFocus()
Start-Sleep -Milliseconds 300
$window = [IntPtr](Get-Window).Current.NativeWindowHandle
[void][T.W]::PostMessageW($window, 0x100, [IntPtr]0x51, [IntPtr]0x00100001)
[void][T.W]::PostMessageW($window, 0x101, [IntPtr]0x51, [IntPtr]0xC0100001L)
$null = Wait-For { (Get-Value (Get-Field)).Length -eq 1 }
Write-All 'key'
$p = (Get-Field).GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern)
$p.SetValue('qmarker')
$null = Wait-For { (Get-Value (Get-Field)).Length -eq 7 }
Write-All 'set'
"#;

#[test]
fn other_programs_cannot_read_the_password() {
    let mut window = Window::start("read", BUILD_ID);
    window.ready(Logon::Out, Stage::Out, "");
    let script = window.folder.join("read.ps1");
    fs::write(&script, READ_WINDOW).unwrap();
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
        ])
        .arg("-File")
        .arg(&script)
        .args(["-Id", &window.child.id().to_string()])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{errors}\n{text}");

    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.contains(&"password|True"), "{text}");
    // The dots prove that both texts arrived in the field.
    assert!(lines.contains(&"key|*"), "{text}");
    assert!(lines.contains(&"set|*******"), "{text}");
    for line in lines {
        let (_, value) = line.split_once('|').unwrap();
        assert!(!value.contains("marker"), "{line}");
        assert!(!value.eq_ignore_ascii_case("q"), "{line}");
    }
}
