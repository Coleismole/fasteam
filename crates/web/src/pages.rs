//! The address of each page. The only place that makes one.

use hushwisp_ipc::Page;

/// Turns the account id of a person into the SteamID that stands in an address.
const PERSON: u64 = 0x0110_0001_0000_0000;

/// `id` is the one that belongs to the page: an app, a friend or 0.
pub fn address(page: Page, id: u32) -> String {
    const STORE: &str = "https://store.steampowered.com";
    const COMMUNITY: &str = "https://steamcommunity.com";
    match page {
        Page::Store => format!("{STORE}/"),
        Page::StoreApp => format!("{STORE}/app/{id}/"),
        Page::Cart => format!("{STORE}/cart/"),
        Page::Community => format!("{COMMUNITY}/"),
        Page::Profile => format!("{COMMUNITY}/profiles/{}", PERSON | u64::from(id)),
        Page::Market => format!("{COMMUNITY}/market/"),
        Page::Workshop if id == 0 => format!("{COMMUNITY}/workshop/"),
        Page::Workshop => format!("{COMMUNITY}/app/{id}/workshop/"),
        Page::Chat => format!("{COMMUNITY}/chat/"),
        Page::Requests => format!("{COMMUNITY}/my/friends/pending"),
        Page::News => format!("{COMMUNITY}/my/notifications"),
        Page::Support => "https://help.steampowered.com/".to_owned(),
        Page::Inventory => format!("{COMMUNITY}/my/inventory/"),
    }
}

/// `id` has only letters, digits and `_`: the reader of the messages has checked it.
pub fn licence(id: &str) -> String {
    format!("https://store.steampowered.com/eula/{id}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Address, Guard, Verdict};

    #[test]
    fn every_page_is_allowed_by_the_rules() {
        let mut seen = Vec::new();
        for page in (0..=u8::MAX).filter_map(Page::from_u8) {
            for id in [0, 10, u32::MAX] {
                let address = address(page, id);
                assert!(Address::parse(&address).is_some_and(|a| a.is_ours()));
                assert!(Guard::default().page(&address, false) == Verdict::Allow);
                seen.push(address);
            }
        }
        seen.dedup();
        // 12 pages, of which three differ by id.
        assert_eq!(seen.len(), 9 + 3 * 3);
        let licence = licence("10_eula_0");
        assert_eq!(licence, "https://store.steampowered.com/eula/10_eula_0");
        assert!(Guard::default().page(&licence, false) == Verdict::Allow);
    }

    #[test]
    fn addresses() {
        for (page, id, end) in [
            (Page::Store, 0, "store.steampowered.com/"),
            (Page::StoreApp, 10, "store.steampowered.com/app/10/"),
            (Page::Cart, 0, "store.steampowered.com/cart/"),
            (Page::Community, 0, "steamcommunity.com/"),
            (Page::Market, 0, "steamcommunity.com/market/"),
            (Page::Workshop, 0, "steamcommunity.com/workshop/"),
            (Page::Workshop, 10, "steamcommunity.com/app/10/workshop/"),
            (Page::Chat, 0, "steamcommunity.com/chat/"),
            (Page::Requests, 0, "steamcommunity.com/my/friends/pending"),
            (Page::News, 0, "steamcommunity.com/my/notifications"),
            (Page::Support, 0, "help.steampowered.com/"),
            (Page::Inventory, 0, "steamcommunity.com/my/inventory/"),
        ] {
            assert_eq!(address(page, id), format!("https://{end}"));
        }
        let profile = address(Page::Profile, 7);
        let number = profile.strip_prefix("https://steamcommunity.com/profiles/");
        let number: u64 = number.unwrap().parse().unwrap();
        assert_eq!(number, 0x0110_0001_0000_0007);
    }
}
