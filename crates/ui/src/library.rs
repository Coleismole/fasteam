//! The game list: one compact table, what of it is visible, and the model that Slint draws from.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use hushwisp_ipc::{
    Kind, Row, INSTALLED, INSTALL_KNOWN, MINUTES_KNOWN, PARTLY, PLAYED_KNOWN, UPDATE_NEEDED,
};
use icu_normalizer::DecomposingNormalizerBorrowed;
use slint::{Model, ModelNotify, ModelTracker};

use crate::covers::{Cover, Covers};
use crate::{fonts, GameRow};

const UNKNOWN: &str = "Unknown";

/// One entry. Its name, art path and folded name follow each other in `Table::text`.
struct App {
    id: u32,
    minutes: u32,
    last_played: u32,
    art_time: u32,
    start: u32,
    fold_len: u32,
    name_len: u8,
    art_len: u8,
    kind: Kind,
    flags: u8,
}

/// All entries, sorted by name. No `Debug`: it says what somebody owns and plays.
pub struct Table {
    text: String,
    apps: Vec<App>,
    pub unknown: u32,
    pub utc_offset_min: i16,
}

#[derive(Default)]
pub struct TableBuilder {
    text: String,
    apps: Vec<App>,
}

impl TableBuilder {
    pub fn push(&mut self, row: &Row) {
        let start = self.text.len() as u32;
        self.text.push_str(row.name);
        self.text.push_str(row.art);
        let fold_start = self.text.len();
        fold(row.name, &mut self.text);
        self.apps.push(App {
            id: row.id,
            minutes: row.minutes,
            last_played: row.last_played,
            art_time: row.art_time,
            start,
            fold_len: (self.text.len() - fold_start) as u32,
            // Both lengths are one byte on the wire.
            name_len: row.name.len() as u8,
            art_len: row.art.len() as u8,
            kind: row.kind,
            flags: row.flags,
        });
    }

    pub fn len(&self) -> usize {
        self.apps.len()
    }

    pub fn finish(self, unknown: u32, utc_offset_min: i16) -> Table {
        let mut table = Table {
            text: self.text,
            apps: self.apps,
            unknown,
            utc_offset_min,
        };
        table.text.shrink_to_fit();
        let mut apps = std::mem::take(&mut table.apps);
        apps.sort_by(|a, b| {
            let (left, right) = (table.fold(a), table.fold(b));
            // A missing name goes last.
            (left.is_empty().cmp(&right.is_empty()))
                .then_with(|| compare_names(left, right))
                .then(a.id.cmp(&b.id))
        });
        apps.shrink_to_fit();
        table.apps = apps;
        table
    }
}

impl Table {
    fn slice(&self, start: usize, len: usize) -> &str {
        &self.text[start..start + len]
    }

    fn name(&self, app: &App) -> &str {
        self.slice(app.start as usize, app.name_len.into())
    }

    fn art(&self, app: &App) -> &str {
        let start = app.start as usize + usize::from(app.name_len);
        self.slice(start, app.art_len.into())
    }

    fn fold(&self, app: &App) -> &str {
        let start = app.start as usize + usize::from(app.name_len) + usize::from(app.art_len);
        self.slice(start, app.fold_len as usize)
    }

    fn find(&self, id: u32) -> Option<usize> {
        self.apps.iter().position(|app| app.id == id)
    }

    /// Positions of the entries to show, in order.
    fn select(&self, filter: &Filter) -> Vec<u32> {
        let mut query = String::new();
        fold(&filter.search, &mut query);
        let words: Vec<&str> = query.split_whitespace().collect();
        let fits = |app: &App| {
            let shown = match filter.show {
                Show::All => true,
                Show::Installed => app.installed() == Some(true),
                Show::NotInstalled => app.installed() == Some(false),
            };
            shown
                && (filter.extras || matches!(app.kind, Kind::Game | Kind::Application))
                && words.iter().all(|word| self.fold(app).contains(word))
        };
        let mut visible: Vec<u32> = (0..self.apps.len() as u32)
            .filter(|&at| fits(&self.apps[at as usize]))
            .collect();
        // Known values first, large ones before small ones. The sort is stable, so equal ones stay
        // ordered by name.
        let known_first = |value: fn(&App) -> Option<u32>| {
            move |a: &u32, b: &u32| {
                let of = |at: &u32| value(&self.apps[*at as usize]);
                of(b).cmp(&of(a))
            }
        };
        match filter.sort {
            Sort::Name => {}
            Sort::LastPlayed => visible.sort_by(known_first(App::played)),
            Sort::Playtime => visible.sort_by(known_first(App::minutes)),
        }
        visible
    }
}

impl App {
    fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    fn installed(&self) -> Option<bool> {
        self.has(INSTALL_KNOWN).then(|| self.has(INSTALLED))
    }

    fn minutes(&self) -> Option<u32> {
        self.has(MINUTES_KNOWN).then_some(self.minutes)
    }

    fn played(&self) -> Option<u32> {
        self.has(PLAYED_KNOWN).then_some(self.last_played)
    }

    fn state_text(&self) -> &'static str {
        match self.installed() {
            None => UNKNOWN,
            Some(false) if self.has(PARTLY) => "Not finished",
            Some(false) => "Not installed",
            Some(true) if self.has(UPDATE_NEEDED) => "Installed, update needed",
            Some(true) => "Installed",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Show {
    All,
    Installed,
    NotInstalled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Name,
    LastPlayed,
    Playtime,
}

/// An app with an update or a begun install.
pub struct Unfinished {
    pub id: u32,
    pub name: String,
    pub state: &'static str,
    pub partly: bool,
}

pub struct Filter {
    pub search: String,
    pub show: Show,
    pub sort: Sort,
    /// Also demos, tools and betas. Software is always shown: the user owns it like a game.
    pub extras: bool,
}

/// Appends `text` as the search sees it: lower case, no accents or trademark signs, every other
/// sign as one space.
pub fn fold(text: &str, out: &mut String) {
    const NFKD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfkd();
    let start = out.len();
    // Trademark signs go first: NFKD would make letters of them.
    let signs = |c: &char| {
        !matches!(
            c,
            '\u{2122}' | '\u{2120}' | '\u{ae}' | '\u{a9}' | '\u{2117}'
        )
    };
    let plain = NFKD.normalize_iter(text.chars().filter(signs));
    for c in plain.flat_map(char::to_lowercase) {
        match c {
            '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' => {}
            // Voice marks of Kana. Without them two different names could become equal.
            '\u{3099}' | '\u{309a}' => out.push(c),
            c if c.is_alphanumeric() => out.push(c),
            _ if out.len() == start || out.ends_with(' ') => {}
            _ => out.push(' '),
        }
    }
    if out.len() > start && out.ends_with(' ') {
        out.pop();
    }
}

/// Numbers inside the names compare as numbers.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        let (left, right) = (digits(a), digits(b));
        if left > 0 && right > 0 {
            let value = |text: &[u8], len: usize| {
                let zeros = text[..len].iter().take_while(|&&c| c == b'0').count();
                (len - zeros, text[zeros..len].to_vec())
            };
            // Without leading zeros the longer number is the larger one.
            let order = value(a, left).cmp(&value(b, right));
            if order.is_ne() {
                return order;
            }
            (a, b) = (&a[left..], &b[right..]);
            continue;
        }
        // Bytes of UTF-8 have the same order as the characters.
        match (a.split_first(), b.split_first()) {
            (Some((x, rest_a)), Some((y, rest_b))) if x == y => (a, b) = (rest_a, rest_b),
            (x, y) => return x.map(|x| x.0).cmp(&y.map(|y| y.0)),
        }
    }
}

fn digits(text: &[u8]) -> usize {
    text.iter().take_while(|c| c.is_ascii_digit()).count()
}

fn playtime_text(minutes: Option<u32>) -> String {
    match minutes {
        None => UNKNOWN.to_owned(),
        Some(0) => "Never played".to_owned(),
        Some(1) => "1 minute".to_owned(),
        Some(minutes @ 2..=59) => format!("{minutes} minutes"),
        Some(minutes) => {
            // Rounded to tenths of an hour, above 100 hours to hours.
            let tenths = (u64::from(minutes) + 3) / 6;
            match (tenths / 10, tenths % 10) {
                (1, 0) => "1 hour".to_owned(),
                (hours @ ..100, 0) => format!("{hours} hours"),
                (hours @ ..100, tenth) => format!("{hours}.{tenth} hours"),
                _ => format!("{} hours", thousands((minutes + 30) / 60)),
            }
        }
    }
}

fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `now` and `played` are Unix seconds.
fn played_text(played: Option<u32>, now: u64, utc_offset_min: i16) -> String {
    match played {
        None => UNKNOWN.to_owned(),
        Some(0) => "Never".to_owned(),
        Some(played) => day_text(
            day_of(played.into(), utc_offset_min),
            day_of(now, utc_offset_min),
        ),
    }
}

/// Seconds since 1970 at this place.
fn local(seconds: u64, utc_offset_min: i16) -> i64 {
    seconds as i64 + i64::from(utc_offset_min) * 60
}

/// Days since 1 January 1970.
pub fn day_of(seconds: u64, utc_offset_min: i16) -> i64 {
    local(seconds, utc_offset_min).div_euclid(86_400)
}

pub fn day_text(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        _ => date_text(day),
    }
}

/// "14:05".
pub fn clock_text(seconds: u32, utc_offset_min: i16) -> String {
    let minutes = local(seconds.into(), utc_offset_min).div_euclid(60);
    let minutes = minutes.rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// "3 Mar 2026, 14:05". For a text that can stand for days.
pub fn time_text(seconds: u32, utc_offset_min: i16) -> String {
    let date = date_text(day_of(seconds.into(), utc_offset_min));
    format!("{date}, {}", clock_text(seconds, utc_offset_min))
}

/// `day` counts from 1 January 1970.
fn date_text(day: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // Years that start in March have their leap day at the end. An era is 400 such years.
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let day_of_era = day.rem_euclid(146_097);
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day_of_month = day_of_year - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 2, 0)
    } else {
        (month - 10, 1)
    };
    let year = era * 400 + year + next;
    format!("{day_of_month} {} {year}", MONTHS[month as usize])
}

pub fn first_letter(name: &str) -> String {
    match name.chars().find(|c| c.is_alphanumeric()) {
        Some(c) => c.to_uppercase().collect(),
        None => "?".to_owned(),
    }
}

/// Builds a row only when Slint draws it.
pub struct Games {
    table: RefCell<Option<Table>>,
    visible: RefCell<Vec<u32>>,
    /// App id of the selected entry. It outlives a reload and a filter that hides it.
    selected: Cell<Option<u32>>,
    /// What stands in place of the install state while an app has a job.
    jobs: RefCell<Vec<(u32, &'static str)>>,
    covers: Rc<Covers>,
    notify: ModelNotify,
}

impl Games {
    pub fn new(covers: Rc<Covers>) -> Self {
        Games {
            table: RefCell::default(),
            visible: RefCell::default(),
            selected: Cell::default(),
            jobs: RefCell::default(),
            covers,
            notify: ModelNotify::default(),
        }
    }

    pub fn covers(&self) -> &Covers {
        &self.covers
    }

    pub fn set_table(&self, table: Option<Table>, filter: &Filter) {
        if table.is_none() {
            self.selected.set(None);
        }
        *self.table.borrow_mut() = table;
        self.apply(filter);
    }

    pub fn apply(&self, filter: &Filter) {
        *self.visible.borrow_mut() = match &*self.table.borrow() {
            Some(table) => table.select(filter),
            None => Vec::new(),
        };
        self.notify.reset();
    }

    /// Entries of all kinds.
    pub fn total(&self) -> usize {
        self.table.borrow().as_ref().map_or(0, |t| t.apps.len())
    }

    /// Entries that have no details yet and therefore are not in the table.
    pub fn unknown(&self) -> u32 {
        self.table.borrow().as_ref().map_or(0, |t| t.unknown)
    }

    pub fn select(&self, row: usize) {
        if let Some(id) = self.id(row) {
            self.selected.set(Some(id));
        }
    }

    /// Row of the selected entry, if it is visible.
    pub fn selected_row(&self) -> Option<usize> {
        self.row_of(self.selected.get()?)
    }

    pub fn selected_id(&self) -> Option<u32> {
        self.selected_row().and_then(|row| self.id(row))
    }

    /// `None` without an entry or without a name.
    pub fn name(&self, id: u32) -> Option<String> {
        let table = self.table.borrow();
        let table = table.as_ref()?;
        let name = table.name(&table.apps[table.find(id)?]);
        (!name.is_empty()).then(|| name.to_owned())
    }

    pub fn flags(&self, id: u32) -> Option<u8> {
        let table = self.table.borrow();
        let table = table.as_ref()?;
        Some(table.apps[table.find(id)?].flags)
    }

    /// Takes a new install state of one app. What is known about the playtime stays, and so do the
    /// place in the list and the selection. Returns whether other rows have moved.
    pub fn set_state(&self, id: u32, flags: u8, filter: &Filter) -> bool {
        {
            let mut table = self.table.borrow_mut();
            let Some(table) = table.as_mut() else {
                return false;
            };
            let Some(at) = table.find(id) else {
                return false;
            };
            let app = &mut table.apps[at];
            let flags = flags | (app.flags & (MINUTES_KNOWN | PLAYED_KNOWN));
            if app.flags == flags {
                return false;
            }
            app.flags = flags;
        }
        let visible = self.table.borrow().as_ref().map(|t| t.select(filter));
        if visible.as_ref() == Some(&*self.visible.borrow()) {
            self.row_changed(id);
            false
        } else {
            // A filter shows it now, or no longer.
            self.apply(filter);
            true
        }
    }

    pub fn set_jobs(&self, jobs: Vec<(u32, &'static str)>) {
        let old = self.jobs.replace(jobs);
        let new = self.jobs.borrow().clone();
        let changed = |from: &[(u32, &'static str)], to: &[(u32, &'static str)]| {
            let ids = from.iter().filter(|job| !to.contains(job));
            ids.map(|job| job.0).collect::<Vec<_>>()
        };
        for id in [changed(&old, &new), changed(&new, &old)].concat() {
            self.row_changed(id);
        }
    }

    /// Every app that an update or a second try would help, by name.
    pub fn unfinished(&self) -> Vec<Unfinished> {
        let table = self.table.borrow();
        let Some(table) = table.as_ref() else {
            return Vec::new();
        };
        let wanted = |app: &&App| match app.installed() {
            Some(true) => app.has(UPDATE_NEEDED),
            Some(false) => app.has(PARTLY),
            None => false,
        };
        let entry = |app: &App| Unfinished {
            id: app.id,
            name: match table.name(app) {
                "" => UNKNOWN.to_owned(),
                name => name.to_owned(),
            },
            state: app.state_text(),
            partly: app.installed() == Some(false),
        };
        table.apps.iter().filter(wanted).map(entry).collect()
    }

    /// Draws the row of an app again.
    pub fn row_changed(&self, id: u32) {
        if let Some(row) = self.row_of(id) {
            self.notify.row_changed(row);
        }
    }

    /// Only these rows can be seen, so nobody needs the covers of others any more.
    pub fn scrolled(&self, first: usize, count: usize) {
        // Slint creates a row a little before it can be seen.
        let rows = first.saturating_sub(2)..first + count + 2;
        let wanted: Vec<u32> = rows.filter_map(|row| self.id(row)).collect();
        self.covers.keep_only(&wanted);
    }

    fn id(&self, row: usize) -> Option<u32> {
        let at = *self.visible.borrow().get(row)?;
        Some(self.table.borrow().as_ref()?.apps[at as usize].id)
    }

    /// The entry of an app, whether the list shows it or not.
    pub fn entry(&self, id: u32) -> Option<GameRow> {
        let at = self.table.borrow().as_ref()?.find(id)?;
        self.build(at)
    }

    fn build(&self, at: usize) -> Option<GameRow> {
        let table = self.table.borrow();
        let table = table.as_ref()?;
        let app = table.apps.get(at)?;

        let name = match table.name(app) {
            "" => UNKNOWN,
            name => name,
        };
        let jobs = self.jobs.borrow();
        let job = jobs.iter().find(|job| job.0 == app.id);
        let state = job.map_or(app.state_text(), |job| job.1);
        let playtime = playtime_text(app.minutes());
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs());
        let played = played_text(app.played(), now, table.utc_offset_min);
        let cover = self.covers.get(&Cover {
            id: app.id,
            art: table.art(app),
            art_time: app.art_time,
        });
        Some(GameRow {
            label: format!("{name}. {state}. Playtime: {playtime}. Last played: {played}.").into(),
            name: name.into(),
            font: fonts::family(name).into(),
            state: state.into(),
            playtime: playtime.into(),
            played: played.into(),
            letter: first_letter(table.name(app)).into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
        })
    }

    fn row_of(&self, id: u32) -> Option<usize> {
        let table = self.table.borrow();
        let apps = &table.as_ref()?.apps;
        let visible = self.visible.borrow();
        visible.iter().position(|&at| apps[at as usize].id == id)
    }
}

impl Model for Games {
    type Data = GameRow;

    fn row_count(&self) -> usize {
        self.visible.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<GameRow> {
        let at = *self.visible.borrow().get(row)?;
        self.build(at as usize)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KNOWN: u8 = INSTALL_KNOWN | MINUTES_KNOWN | PLAYED_KNOWN;

    fn row(id: u32, name: &str) -> Row<'_> {
        Row {
            id,
            kind: Kind::Game,
            flags: ALL_KNOWN,
            minutes: 0,
            last_played: 0,
            art_time: 0,
            name,
            art: "",
        }
    }

    fn table(rows: &[Row]) -> Table {
        let mut builder = TableBuilder::default();
        rows.iter().for_each(|row| builder.push(row));
        builder.finish(0, 0)
    }

    fn all() -> Filter {
        Filter {
            search: String::new(),
            show: Show::All,
            sort: Sort::Name,
            extras: true,
        }
    }

    fn ids(table: &Table, filter: &Filter) -> Vec<u32> {
        let visible = table.select(filter);
        visible
            .iter()
            .map(|&at| table.apps[at as usize].id)
            .collect()
    }

    fn folded(text: &str) -> String {
        let mut out = String::new();
        fold(text, &mut out);
        out
    }

    #[test]
    fn folding() {
        for (text, want) in [
            ("", ""),
            ("  The:  Test-Game!  ", "the test game"),
            ("P\u{f6}k\u{e9} \u{c5}NGSTR\u{d6}M", "poke angstrom"),
            ("Brand\u{2122} Name\u{ae}\u{a9}", "brand name"),
            ("\u{2122}", ""),
            ("\u{ff21}\u{ff22}\u{ff11} \u{2163}", "ab1 iv"),
            ("\u{fb01}re", "fire"),
            ("...", ""),
        ] {
            assert_eq!(folded(text), want, "{text}");
        }
        // Composed and half-width Kana are the same, but voiced and unvoiced ones are not.
        assert_eq!(folded("\u{30ac}"), folded("\u{ff76}\u{ff9e}"));
        assert_ne!(folded("\u{30ac}"), folded("\u{30ab}"));
        assert_eq!(folded("\u{ac00}"), folded("\u{1100}\u{1161}"));
        // Appending works in the middle of a longer text.
        let mut out = "x ".to_owned();
        fold(" A ", &mut out);
        assert_eq!(out, "x a");
    }

    #[test]
    fn sorting_by_name() {
        let names = [
            "Zed",
            "Part 10",
            "",
            "Part 9",
            "part 09 b",
            "\u{c9}clair",
            "Part",
            "Part 99999999999999999999999",
            "Part 100000000000000000000000",
        ];
        let rows: Vec<Row> = (1..).zip(names).map(|(id, name)| row(id, name)).collect();
        assert_eq!(ids(&table(&rows), &all()), [6, 7, 4, 5, 2, 8, 9, 1, 3]);
        // The order does not depend on the order of arrival.
        let turned: Vec<Row> = rows.into_iter().rev().collect();
        assert_eq!(ids(&table(&turned), &all()), [6, 7, 4, 5, 2, 8, 9, 1, 3]);
        assert_eq!(compare_names("a 007", "a 7"), Ordering::Equal);
    }

    #[test]
    fn sorting_by_values_puts_unknown_last_and_ties_by_name() {
        let mut rows: Vec<Row> = (1..)
            .zip(["e", "d", "c", "b", "a"])
            .map(|(id, n)| row(id, n))
            .collect();
        rows[0].minutes = 5;
        rows[1].minutes = 50;
        rows[2].minutes = 5;
        rows[3].flags &= !MINUTES_KNOWN;
        rows[3].minutes = 999;
        for row in &mut rows {
            row.last_played = row.minutes;
        }
        rows[3].flags &= !PLAYED_KNOWN;
        let table = table(&rows);
        for sort in [Sort::Playtime, Sort::LastPlayed] {
            assert_eq!(ids(&table, &Filter { sort, ..all() }), [2, 3, 1, 5, 4]);
        }
    }

    #[test]
    fn filters_and_search() {
        let mut rows = vec![
            row(1, "Red River Rally"),
            row(2, "River Red"),
            row(3, "Blue: Red-Line"),
            row(4, "Redwood"),
            row(5, "Red Tool"),
            row(6, "Paint Program"),
            row(7, "Sample Demo"),
            row(8, "Sample Beta"),
        ];
        rows[0].flags |= INSTALLED;
        rows[1].flags = INSTALLED | MINUTES_KNOWN; // the state is not known
        rows[4].kind = Kind::Tool;
        rows[5].kind = Kind::Application;
        rows[6].kind = Kind::Demo;
        rows[7].kind = Kind::Beta;
        let table = table(&rows);
        let find = |search: &str| {
            let search = search.to_owned();
            let mut found = ids(&table, &Filter { search, ..all() });
            found.sort();
            found
        };
        assert_eq!(find(""), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(find("  RED  river "), [1, 2]);
        assert_eq!(find("red-line"), [3]);
        assert_eq!(find("r\u{e9}d wood"), [4]);
        assert_eq!(find("green"), [0; 0]);
        // Only signs are no search.
        assert_eq!(find("!?").len(), 8);

        let show = |show| ids(&table, &Filter { show, ..all() });
        assert_eq!(show(Show::Installed), [1]);
        assert_eq!(show(Show::NotInstalled), [3, 6, 5, 4, 8, 7]);
        let games = Filter {
            extras: false,
            ..all()
        };
        assert_eq!(ids(&table, &games), [3, 6, 1, 4, 2]);
    }

    #[test]
    fn states() {
        for (flags, want) in [
            (0, "Unknown"),
            (INSTALLED, "Unknown"),
            (INSTALL_KNOWN, "Not installed"),
            (INSTALL_KNOWN | UPDATE_NEEDED, "Not installed"),
            (INSTALL_KNOWN | INSTALLED, "Installed"),
            (
                INSTALL_KNOWN | INSTALLED | UPDATE_NEEDED,
                "Installed, update needed",
            ),
            (INSTALL_KNOWN | PARTLY, "Not finished"),
            (INSTALL_KNOWN | PARTLY | UPDATE_NEEDED, "Not finished"),
            (PARTLY, "Unknown"),
        ] {
            let row = Row {
                flags,
                ..row(1, "a")
            };
            assert_eq!(table(&[row]).apps[0].state_text(), want);
        }
    }

    #[test]
    fn playtimes() {
        for (minutes, want) in [
            (0, "Never played"),
            (1, "1 minute"),
            (35, "35 minutes"),
            (59, "59 minutes"),
            (60, "1 hour"),
            (90, "1.5 hours"),
            (120, "2 hours"),
            (744, "12.4 hours"),
            (5_999, "100 hours"),
            (6_000, "100 hours"),
            (72_240, "1,204 hours"),
            (60_000_000, "1,000,000 hours"),
            (u32::MAX - 30, "71,582,788 hours"),
        ] {
            assert_eq!(playtime_text(Some(minutes)), want);
        }
        assert_eq!(playtime_text(None), "Unknown");
    }

    #[test]
    fn last_played() {
        const DAY: u32 = 86_400;
        let now = 1_796_169_600; // 2 Dec 2026, midnight UTC
        let text = |played, offset| played_text(Some(played), now.into(), offset);
        assert_eq!(text(now, 0), "Today");
        assert_eq!(text(now - 1, 0), "Yesterday");
        assert_eq!(text(now - DAY - 1, 0), "30 Nov 2026");
        // The clock may be wrong. Then a date says more than "Today".
        assert_eq!(text(now + DAY, 0), "3 Dec 2026");
        // Five hours west it is still the evening before.
        assert_eq!(text(now - 1, -300), "Today");
        assert_eq!(text(now + 3600, 60), "Today");
        assert_eq!(text(0, 0), "Never");
        assert_eq!(played_text(None, now.into(), 0), "Unknown");
        for (day, want) in [
            (0, "1 Jan 1970"),
            (11_016, "29 Feb 2000"),
            (11_017, "1 Mar 2000"),
            (19_782, "29 Feb 2024"),
            (20_818, "31 Dec 2026"),
            (49_710, "7 Feb 2106"),
        ] {
            assert_eq!(date_text(day), want);
        }
    }

    #[test]
    fn times_of_the_day() {
        for (seconds, offset, want) in [
            (0, 0, "00:00"),
            (0, -1, "23:59"),
            (50_700, 60, "15:05"),
            (86_399, 0, "23:59"),
            (u32::MAX, 840, "20:28"),
        ] {
            assert_eq!(clock_text(seconds, offset), want);
        }
    }

    #[test]
    fn letters() {
        for (name, want) in [
            ("", "?"),
            ("...", "?"),
            ("(the end", "T"),
            ("7 a", "7"),
            ("\u{e9}a", "\u{c9}"),
        ] {
            assert_eq!(first_letter(name), want);
        }
    }
}
