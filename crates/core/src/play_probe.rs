//! What the live test R-1 records about games and their saves. Only with the feature `attended`.
//! Numbers of games stay in memory: the host writes shares and yes or no.

use std::time::Duration;

/// Two rounds over the same games give the same, except for `longest`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayProbe {
    pub games: u32,
    /// The core has their app data, and categories in it.
    pub loaded: u32,
    pub with_categories: u32,
    /// The launch options were read, with a program for at least one of them.
    pub with_options: u32,
    /// Type of a launch option that is none of those that we know.
    pub strange_option: bool,
    /// Quota, app data or category speak of a cloud, and all three agree.
    pub with_cloud: u32,
    pub cloud_agrees: u32,
    /// Which output of `GetQuota` is the number of the app data.
    pub first_is_total: u32,
    pub second_is_total: u32,
    /// A save root that is none of the six, and rules that change one.
    pub strange_root: bool,
    pub root_overrides: bool,
    /// `GetLastKnownSyncState` outside of 0 to 8.
    pub strange_state: bool,
    /// Games with a cloud whose last state passes rule 12.
    pub synced_here: u32,
    pub with_licence: u32,
    pub licence_accepted: bool,
    pub with_launch_text: u32,
    /// The longest look at all files of a game.
    pub longest: Duration,
}

impl PlayProbe {
    pub fn is_same(&self, other: &Self) -> bool {
        let without = |probe: &Self| Self {
            longest: Duration::ZERO,
            ..probe.clone()
        };
        without(self) == without(other)
    }
}
