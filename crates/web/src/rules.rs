//! Which addresses may be opened, and what happens with the others. Pure rules.
//!
//! The browser hands over addresses in its own tidy form: small letters in the host, other scripts
//! as `xn--`, spaces and signs as `%20`. So whatever looks different here is refused, not repaired.

use std::net::{Ipv4Addr, Ipv6Addr};

use hushwisp_ipc::{Page, Show};

use crate::pages;

/// Exact names. No pattern with a star.
const OUR_HOSTS: [&str; 5] = [
    "store.steampowered.com",
    "checkout.steampowered.com",
    "login.steampowered.com",
    "help.steampowered.com",
    "steamcommunity.com",
];
const LOGIN: &str = "login.steampowered.com";
/// Windows does not hand longer ones to a browser reliably.
const MAX_OUTSIDE: usize = 2_000;

/// An https address without a user name.
#[derive(Clone, PartialEq, Eq)]
pub struct Address {
    whole: String,
    /// In small letters, with the port if it is not the usual one.
    host: String,
    /// Without query and fragment.
    path: String,
}

impl Address {
    pub fn parse(text: &str) -> Option<Address> {
        // Before the query a backslash counts as a slash in a browser, which turns it into one. In
        // the query and behind it, it is a sign like any other, and the browser leaves it there.
        let front = text.split(['?', '#']).next().unwrap_or_default();
        if front.contains('\\') || !text.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let rest = strip_scheme(text, "https://")?;
        let (host, rest) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let path = rest.split(['?', '#']).next().unwrap_or_default();
        let host = host.to_ascii_lowercase();
        let host = host.strip_suffix(":443").unwrap_or(&host);
        host_ok(host).then(|| Address {
            whole: text.to_owned(),
            host: host.to_owned(),
            path: path.to_ascii_lowercase(),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.whole
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The same page. What a query adds, such as a language, does not count.
    pub fn is_page(&self, other: &Self) -> bool {
        let path = |of: &Self| of.path.trim_end_matches('/').to_owned();
        self.host == other.host && path(self) == path(other)
    }

    pub fn is_ours(&self) -> bool {
        OUR_HOSTS.contains(&self.host.as_str())
    }

    fn is_checkout(&self) -> bool {
        match self.host.as_str() {
            "checkout.steampowered.com" => true,
            "store.steampowered.com" => {
                self.path == "/checkout" || self.path.starts_with("/checkout/")
            }
            _ => false,
        }
    }

    /// An address of the sign-in can carry a part of it.
    fn may_go_outside(&self) -> bool {
        self.host != LOGIN && self.whole.len() <= MAX_OUTSIDE && !is_this_pc(&self.whole)
    }
}

/// The scheme may be written in capitals.
fn strip_scheme<'a>(text: &'a str, scheme: &str) -> Option<&'a str> {
    let head = text.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| &text[scheme.len()..])
}

/// A name, an IPv4 address or an IPv6 address in brackets, perhaps with a port.
fn host_ok(host: &str) -> bool {
    let (name, port) = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, port)) if ip.parse::<Ipv6Addr>().is_ok() => ("ip", port),
            _ => return false,
        },
        None => host.split_at(host.find(':').unwrap_or(host.len())),
    };
    let port_ok = match port.strip_prefix(':') {
        Some(number) => number.bytes().all(|b| b.is_ascii_digit()) && number.parse::<u16>().is_ok(),
        None => port.is_empty(),
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    // Longer names do not exist, and they would fill the window.
    port_ok
        && (1..=253).contains(&name.len())
        && !name.starts_with('.')
        && name.bytes().all(plain)
        && (!ends_in_number(name) || name.parse::<Ipv4Addr>().is_ok())
}

/// A browser reads such a name as an IPv4 address: `0x7f.1` is this PC.
fn ends_in_number(name: &str) -> bool {
    let name = name.trim_end_matches('.');
    let last = name.rsplit('.').next().unwrap_or_default();
    last.starts_with("0x") || last.bytes().all(|b| b.is_ascii_digit())
}

/// Whether an address of any scheme leads to this PC. Pages look there for a running Steam.
pub fn is_this_pc(address: &str) -> bool {
    let Some((_, rest)) = address.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    if let Some(rest) = host.strip_prefix('[') {
        let ip = rest.split(']').next().unwrap_or_default();
        return ip.parse::<Ipv6Addr>().is_ok_and(|ip| {
            // Both ways to write an IPv4 address in it: `::ffff:127.0.0.1` and `::127.0.0.1`.
            let v4 = ip.to_ipv4();
            ip.is_loopback() || ip.is_unspecified() || v4.is_some_and(is_local)
        });
    }
    let host = host.split(':').next().unwrap_or_default();
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost") || host.parse().is_ok_and(is_local)
}

fn is_local(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_unspecified()
}

/// What to do with a navigation.
#[derive(Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Stop it without a word.
    Cancel,
    /// Stop it, name the host and offer the browser.
    Offer(Address),
    /// Stop it and open this in its place.
    Go(String),
    /// Stop it and ask the window of hushwisp to show this.
    Show(Show),
    /// Stop it and say that only Steam can do that.
    NeedsSteam,
}

/// What the view knows about the page that is open.
#[derive(Default)]
pub struct Guard {
    shown: Option<Address>,
    /// A page is open, but its address is none that we understand.
    unknown: bool,
    payment: bool,
}

impl Guard {
    /// Another page is open now.
    pub fn opened(&mut self, address: &str) {
        self.shown = Address::parse(address);
        self.unknown = self.shown.is_none();
        // A foreign page changes nothing: it is either a payment provider or cannot be open.
        if let Some(page) = self.shown.as_ref().filter(|page| page.is_ours()) {
            self.payment = page.is_checkout();
        }
    }

    pub fn shown(&self) -> Option<&Address> {
        self.shown.as_ref()
    }

    /// What the user must know about the open page before typing anything into it.
    pub fn warning(&self) -> Option<String> {
        if self.unknown {
            let text = "hushwisp cannot tell whose page this is. Do not type anything into it.";
            return Some(text.to_owned());
        }
        let foreign = self.shown.as_ref().filter(|page| !page.is_ours())?;
        let host = foreign.host();
        Some(format!("This page belongs to {host}, not to Steam."))
    }

    pub fn payment(&self) -> bool {
        self.payment
    }

    fn on_our_page(&self) -> bool {
        self.shown.as_ref().is_some_and(Address::is_ours)
    }

    /// The whole page wants to go there, or a new window. The caller never opens a new window.
    pub fn page(&self, address: &str, click: bool) -> Verdict {
        match Address::parse(address) {
            Some(_) if is_this_pc(address) => Verdict::Cancel,
            Some(to) if to.is_ours() || self.payment => Verdict::Allow,
            Some(to) if click => Verdict::Offer(to),
            Some(_) => Verdict::Cancel,
            None => self.external(address, click),
        }
    }

    /// A frame wants to go there.
    pub fn frame(&self, address: &str, click: bool) -> Verdict {
        match address {
            "about:blank" | "about:srcdoc" => Verdict::Allow,
            _ if Address::parse(address).is_none() => self.external(address, click),
            _ if is_this_pc(address) => Verdict::Cancel,
            _ => Verdict::Allow,
        }
    }

    /// Anything that is not https. Windows must never see it: `steam:` would start stock Steam.
    /// The event does not say which frame started a navigation, so a click in a foreign frame counts
    /// as one on the page around it. It can only reach what `steam` lists, and starts nothing.
    pub fn external(&self, address: &str, click: bool) -> Verdict {
        match strip_scheme(address, "steam:") {
            Some(rest) if click && self.on_our_page() => self.steam(rest),
            _ => Verdict::Cancel,
        }
    }

    fn steam(&self, rest: &str) -> Verdict {
        let Some(rest) = rest.strip_prefix("//") else {
            return Verdict::NeedsSteam;
        };
        let (verb, argument) = rest.split_once('/').unwrap_or((rest, ""));
        match verb.to_ascii_lowercase().as_str() {
            "store" => match app_id(argument) {
                Some(id) => Verdict::Go(pages::address(Page::StoreApp, id)),
                None => Verdict::NeedsSteam,
            },
            "install" => match app_id(argument) {
                Some(id) => Verdict::Show(Show::Game(id)),
                None => Verdict::NeedsSteam,
            },
            // Only https inside, so this cannot come back here.
            "openurl" => match Address::parse(argument).map(|_| self.page(argument, true)) {
                Some(Verdict::Allow) => Verdict::Go(argument.to_owned()),
                Some(Verdict::Offer(to)) => Verdict::Offer(to),
                _ => Verdict::NeedsSteam,
            },
            "friends" if argument.is_empty() => Verdict::Show(Show::Friends),
            "open"
                if argument
                    .trim_end_matches('/')
                    .eq_ignore_ascii_case("friends") =>
            {
                Verdict::Show(Show::Friends)
            }
            _ => Verdict::NeedsSteam,
        }
    }

    /// Only the voice chat of Valve may ask for it, and only while it is the page itself.
    pub fn may_ask_for_microphone(&self, origin: &str) -> bool {
        let voice = |a: &Address| a.host == "steamcommunity.com";
        Address::parse(origin).as_ref().is_some_and(voice) && self.shown.as_ref().is_some_and(voice)
    }

    /// What the button Open in browser opens: what was offered last, else the page itself.
    pub fn outside<'a>(&'a self, offer: Option<&'a Address>) -> Option<&'a Address> {
        let shown = self.shown.as_ref();
        if shown.is_some_and(|page| page.host == LOGIN) {
            return None;
        }
        offer.or(shown).filter(|to| to.may_go_outside())
    }
}

/// 1 to 10 digits that fit, perhaps with a slash behind them. There is no app 0.
fn app_id(text: &str) -> Option<u32> {
    let digits = text.strip_suffix('/').unwrap_or(text);
    let good = (1..=10).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    good.then(|| digits.parse().ok())?.filter(|&id| id != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORE: &str = "https://store.steampowered.com/";
    const CHECKOUT: &str = "https://checkout.steampowered.com/checkout/?purchasetype=self";
    const LOGIN_PAGE: &str = "https://login.steampowered.com/jwt/refresh";

    fn at(address: &str) -> Guard {
        let mut guard = Guard::default();
        guard.opened(address);
        guard
    }

    /// One word per verdict, because an address must not be printable by accident.
    fn word(verdict: &Verdict) -> String {
        match verdict {
            Verdict::Allow => "allow".into(),
            Verdict::Cancel => "cancel".into(),
            Verdict::Offer(to) => format!("offer {}", to.host()),
            Verdict::Go(to) => format!("go {to}"),
            Verdict::Show(Show::Friends) => "friends".into(),
            Verdict::Show(Show::Game(id)) => format!("game {id}"),
            Verdict::Show(_) => "another part of the window".into(),
            Verdict::NeedsSteam => "needs steam".into(),
        }
    }

    #[test]
    fn our_hosts() {
        for good in [
            "https://store.steampowered.com",
            "https://store.steampowered.com/",
            "https://store.steampowered.com:443/app/10/",
            "HTTPS://Store.SteamPowered.COM/",
            "https://store.steampowered.com?l=english",
            "https://store.steampowered.com#top",
            "https://checkout.steampowered.com/checkout/",
            "https://login.steampowered.com/",
            "https://help.steampowered.com/en/",
            "https://steamcommunity.com/chat/",
            "https://steamcommunity.com/linkfilter/?u=https://example.com/@x",
        ] {
            assert!(Address::parse(good).is_some_and(|a| a.is_ours()), "{good}");
            for click in [false, true] {
                assert_eq!(word(&at(STORE).page(good, click)), "allow", "{good}");
            }
        }
    }

    #[test]
    fn hosts_that_only_look_like_ours() {
        for (address, host) in [
            (
                "https://steampowered.com.example/",
                "steampowered.com.example",
            ),
            (
                "https://store.steampowered.com.example/",
                "store.steampowered.com.example",
            ),
            (
                "https://store.steampowered.com./",
                "store.steampowered.com.",
            ),
            (
                "https://store.steampowered.com:8443/",
                "store.steampowered.com:8443",
            ),
            ("https://steampowered.com/", "steampowered.com"),
            ("https://www.steamcommunity.com/", "www.steamcommunity.com"),
            ("https://xsteamcommunity.com/", "xsteamcommunity.com"),
            ("https://steamcommunity.co/", "steamcommunity.co"),
            (
                "https://xn--stamcommunity-ojb.com/",
                "xn--stamcommunity-ojb.com",
            ),
            ("https://example.com/store.steampowered.com", "example.com"),
            (
                "https://example.com?https://store.steampowered.com/",
                "example.com",
            ),
            (
                "https://example.com#@store.steampowered.com/",
                "example.com",
            ),
            ("https://93.184.216.34/", "93.184.216.34"),
            ("https://[2001:db8::1]:444/", "[2001:db8::1]:444"),
        ] {
            let guard = at(STORE);
            assert_eq!(
                word(&guard.page(address, true)),
                format!("offer {host}"),
                "{address}"
            );
            assert_eq!(word(&guard.page(address, false)), "cancel", "{address}");
        }
    }

    #[test]
    fn everything_else_is_cancelled() {
        for bad in [
            "",
            "https://",
            "https:///",
            "https://?x",
            "https:/store.steampowered.com/",
            "https:store.steampowered.com",
            "https://user@store.steampowered.com/",
            "https://store.steampowered.com@example.com/",
            "https://store.steampowered.com:pass@example.com/",
            "https://store.steampowered.com\\@example.com/",
            "https://example.com\\.store.steampowered.com/",
            "https://store.steampowered.com:/x y",
            "https://store.steampowered.com:99999/",
            "https://store.steampowered.com:+443/",
            "https://.store.steampowered.com/",
            "https://store.steampowered.com%2eexample/",
            "https://store.steampowered\u{ff0e}com/",
            "https://st\u{43e}re.steampowered.com/",
            "https://steamcommunity.com\u{2044}x.example/",
            "https://store.steampowered.com/\u{202e}",
            "https://store.steampowered.com/\n",
            " https://store.steampowered.com/",
            &format!("https://{}.example/", "a.".repeat(130)),
            "https://[::1/",
            "https://[x]/",
            "http://store.steampowered.com/",
            "HTTP://example.com/",
            "file:///C:/Windows/",
            "data:text/html,x",
            "blob:https://store.steampowered.com/1",
            "javascript:alert(1)",
            "about:blank",
            "about:srcdoc",
            "edge://settings",
            "view-source:https://store.steampowered.com/",
            "ftp://example.com/",
            "mailto:somebody@example.com",
            "ms-settings:privacy",
            "steam",
            "steamx://store/10",
            "//store.steampowered.com/",
        ] {
            // Not even in payment mode, and not by a click.
            for guard in [at(STORE), at(CHECKOUT)] {
                assert_eq!(word(&guard.page(bad, true)), "cancel", "{bad:?}");
                assert_eq!(word(&guard.page(bad, false)), "cancel", "{bad:?}");
            }
        }
    }

    #[test]
    fn backslashes() {
        // The browser keeps them there, and a page can add them without a navigation.
        for tail in ["?\\", "#\\", "?q=a\\b", "x?a#\\@example.com/"] {
            let ours = format!("{STORE}{tail}");
            assert_eq!(word(&at(STORE).page(&ours, false)), "allow", "{ours}");
            let mut guard = at(CHECKOUT);
            guard.opened(&format!("https://pay.example/{tail}"));
            assert_eq!(guard.shown().map(Address::host), Some("pay.example"));
            assert!(guard.payment() && guard.warning().unwrap().contains("pay.example"));
        }
        for bad in [
            "https://pay.example\\?x",
            "https://pay.example/\\#x",
            "https:\\\\pay.example/",
        ] {
            assert!(Address::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn warnings() {
        assert!(Guard::default().warning().is_none());
        let mut guard = at(CHECKOUT);
        assert!(guard.warning().is_none());
        for unknown in ["", "about:blank", "https://pay.example/\u{e9}"] {
            guard.opened(unknown);
            assert!(guard.shown().is_none() && guard.payment());
            let text = guard.warning().unwrap();
            assert!(text.contains("cannot tell whose page"), "{unknown:?}");
        }
        guard.opened(STORE);
        assert!(guard.warning().is_none());
    }

    #[test]
    fn numbers_as_hosts() {
        for untidy in [
            "0x7f.1",
            "0X7F.1:8080",
            "2130706433",
            "127.1",
            "0177.0.0.1",
            "127.0.0.1.",
            "example.1",
            "example.0x1",
            "256.1.1.1",
            "[::127.0.0.1]",
            "[::ffff:127.0.0.1]",
        ] {
            let address = format!("https://{untidy}/");
            assert_eq!(word(&at(STORE).page(&address, true)), "cancel", "{untidy}");
            let steam = format!("steam://openurl/{address}");
            let verdict = at(STORE).page(&steam, true);
            assert_eq!(word(&verdict), "needs steam", "{untidy}");
        }
        for good in [
            "93.184.216.34",
            "1.example",
            "0x7f.example",
            "127.1.example",
        ] {
            let verdict = at(STORE).page(&format!("steam://openurl/https://{good}/"), true);
            assert_eq!(word(&verdict), format!("offer {good}"));
        }
    }

    #[test]
    fn long_addresses() {
        let long = |host: &str| format!("https://{host}/{}", "a".repeat(3_000));
        let guard = at(STORE);
        let ours = long("store.steampowered.com");
        assert_eq!(word(&guard.page(&ours, false)), "allow");
        assert_eq!(word(&guard.page(&long("example.com"), false)), "cancel");
        let offer = guard.page(&long("example.com"), true);
        assert_eq!(word(&offer), "offer example.com");
        // Named, but the button stays off.
        let Verdict::Offer(to) = offer else {
            panic!("no offer")
        };
        assert!(guard.outside(Some(&to)).is_none());
        assert!(at(&ours).outside(None).is_none());
        let steam = format!("steam://openurl/{ours}");
        assert_eq!(word(&guard.page(&steam, true)), format!("go {ours}"));
    }

    #[test]
    fn payment_mode() {
        let mut guard = Guard::default();
        assert!(!guard.payment() && guard.shown().is_none());
        let provider = "https://pay.example/session";
        for (page, payment) in [
            (STORE, false),
            ("https://store.steampowered.com/cart/", false),
            ("https://store.steampowered.com/checkouts/", false),
            ("https://store.steampowered.com/app/10/?x=/checkout/", false),
            ("https://store.steampowered.com/checkout?x=1", true),
            ("https://store.steampowered.com/", false),
            ("https://store.steampowered.com/Checkout/x", true),
            (provider, true),
            ("https://bank.example:8443/3ds", true),
            (CHECKOUT, true),
            (provider, true),
            ("https://steamcommunity.com/checkout/", false),
            (CHECKOUT, true),
            (LOGIN_PAGE, false),
            // Cannot happen, and changes nothing.
            (provider, false),
        ] {
            guard.opened(page);
            assert_eq!(guard.payment(), payment, "{page}");
            let expected = if payment { "allow" } else { "cancel" };
            assert_eq!(word(&guard.page(provider, false)), expected, "{page}");
        }
        // An empty page inside a payment does not end it.
        let mut guard = at(CHECKOUT);
        guard.opened("about:blank");
        assert!(guard.payment());
    }

    #[test]
    fn frames() {
        let guard = at("https://steamcommunity.com/");
        for good in [
            "https://example.com/widget",
            "https://store.steampowered.com/widget/10/",
            "about:blank",
            "about:srcdoc",
        ] {
            assert_eq!(word(&guard.frame(good, false)), "allow", "{good}");
        }
        for bad in [
            "http://example.com/",
            "about:config",
            "data:text/html,x",
            "blob:https://example.com/1",
            "javascript:1",
            "file:///C:/",
            "steam://open/friends",
            "steam://run/10",
            "https://127.0.0.1:27060/",
            "https://localhost:27062/",
            "",
        ] {
            assert_eq!(word(&guard.frame(bad, false)), "cancel", "{bad}");
        }
        assert_eq!(word(&guard.frame("steam://run/10", true)), "needs steam");
    }

    #[test]
    fn steam_addresses() {
        let guard = at("https://steamcommunity.com/");
        for (address, expected) in [
            (
                "steam://store/10",
                "go https://store.steampowered.com/app/10/",
            ),
            (
                "STEAM://Store/10/",
                "go https://store.steampowered.com/app/10/",
            ),
            (
                "steam://store/4294967295",
                "go https://store.steampowered.com/app/4294967295/",
            ),
            ("steam://store/4294967296", "needs steam"),
            ("steam://store/00000000010", "needs steam"),
            ("steam://store/0", "needs steam"),
            ("steam://store/", "needs steam"),
            ("steam://store/+1", "needs steam"),
            ("steam://store/10?x", "needs steam"),
            ("steam://store/10/x", "needs steam"),
            ("steam://install/10", "game 10"),
            ("steam://install/x", "needs steam"),
            ("steam://friends", "friends"),
            ("steam://friends/", "friends"),
            ("steam://open/friends", "friends"),
            ("steam://open/friends/", "friends"),
            ("steam://friends/message/1", "needs steam"),
            ("steam://open/games", "needs steam"),
            ("steam://run/10", "needs steam"),
            ("steam://rungameid/10", "needs steam"),
            ("steam://uninstall/10", "needs steam"),
            ("steam:", "needs steam"),
            ("steam:store/10", "needs steam"),
            ("steam://", "needs steam"),
            (
                "steam://openurl/https://steamcommunity.com/market/",
                "go https://steamcommunity.com/market/",
            ),
            ("steam://openurl/https://example.com/x", "offer example.com"),
            ("steam://openurl/http://example.com/", "needs steam"),
            ("steam://openurl/https://127.0.0.1/", "needs steam"),
            ("steam://openurl/steam://run/10", "needs steam"),
            (
                "steam://openurl/steam://openurl/https://steamcommunity.com/",
                "needs steam",
            ),
            ("steam://openurl/", "needs steam"),
            (
                "steam://openurl_external/https://example.com/",
                "needs steam",
            ),
        ] {
            assert_eq!(word(&guard.page(address, true)), expected, "{address}");
            assert_eq!(word(&guard.external(address, true)), expected, "{address}");
            assert_eq!(word(&guard.page(address, false)), "cancel", "{address}");
        }
        // Only a page of ours may ask for anything.
        let mut guard = at(CHECKOUT);
        guard.opened("https://pay.example/");
        assert_eq!(word(&guard.page("steam://install/10", true)), "cancel");
        let empty = Guard::default();
        assert_eq!(word(&empty.page("steam://install/10", true)), "cancel");
    }

    #[test]
    fn this_pc() {
        for local in [
            "http://127.0.0.1:27060/x",
            "https://localhost:27062/",
            "http://localhost",
            "http://LOCALHOST./",
            "http://steam.localhost/",
            "ws://127.0.0.1:27060/clientsocket/",
            "wss://localhost/",
            "http://127.1.2.3/",
            "http://0.0.0.0:27060/",
            "http://[::1]:27060/",
            "http://[::]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::7f00:1]/",
            "http://user@127.0.0.1/",
        ] {
            assert!(is_this_pc(local), "{local}");
        }
        for other in [
            "https://store.steampowered.com/",
            "https://example.com/?u=http://127.0.0.1/",
            "https://localhost.example/",
            "https://127.example/",
            "https://notlocalhost/",
            "https://[2001:db8::1]/",
            "about:blank",
            "",
        ] {
            assert!(!is_this_pc(other), "{other}");
        }
        // A payment page cannot get there either.
        for address in ["https://127.0.0.1/", "https://localhost/", "https://[::1]/"] {
            assert_eq!(word(&at(CHECKOUT).page(address, true)), "cancel");
        }
    }

    #[test]
    fn the_browser_button() {
        let offer = Address::parse("https://example.com/x").unwrap();
        let target = |guard: &Guard, offer| guard.outside(offer).map(|a| a.as_str().to_owned());
        assert_eq!(target(&at(STORE), None).as_deref(), Some(STORE));
        let both = target(&at(STORE), Some(&offer));
        assert_eq!(both.as_deref(), Some("https://example.com/x"));
        assert_eq!(target(&at(LOGIN_PAGE), None), None);
        assert_eq!(target(&at(LOGIN_PAGE), Some(&offer)), None);
        let login = Address::parse(LOGIN_PAGE).unwrap();
        assert_eq!(target(&at(STORE), Some(&login)), None);
        assert_eq!(target(&Guard::default(), None), None);
    }

    #[test]
    fn microphone() {
        let chat = "https://steamcommunity.com/chat/";
        assert!(at(chat).may_ask_for_microphone("https://steamcommunity.com/"));
        for other in [
            STORE,
            "https://example.com/",
            "http://steamcommunity.com/",
            "",
        ] {
            assert!(!at(chat).may_ask_for_microphone(other), "{other}");
        }
        assert!(!at(STORE).may_ask_for_microphone("https://steamcommunity.com/"));
    }
}
