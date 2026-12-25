//! The part of a conversation the chat holds: some pages of its exchanges in a row, their rows, and
//! the widgets of those built. Scrolled past what it may keep, the pages furthest away are let go.

use crate::history::{Entry, Page};
use crate::ui::chat::Row;
use crate::ui::server::Span;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edge { Older, Newer }

#[derive(Default)]
pub(super) struct Window {
    pub session: String,
    pub entries: Vec<Entry>,
    /// When the exchange before [entries] was, if there's one.
    pub earlier: Option<f64>,
    /// Whether there are exchanges after [entries].
    pub later: bool,
    /// The rows of [entries], each with its exchange.
    pub rows: Vec<(i64, Row)>,
    /// Where the rows built start: [rows] from here on have [widgets] (None for a row that shows nothing).
    pub built: usize,
    pub widgets: Vec<Option<gtk::Widget>>,
}

impl Window {
    /// [page] of [session], as [rows], none built yet.
    pub fn new(session: String, page: Page, rows: Vec<(i64, Row)>) -> Window {
        Window { session, entries: page.entries, earlier: page.earlier, later: page.later, built: rows.len(), rows, widgets: Vec::new() }
    }

    /// The exchanges held, to read again.
    pub fn span(&self) -> Option<Span> {
        let (first, last) = (self.entries.first()?, self.entries.last()?);
        Some(Span { session: self.session.clone(), from: first.id, to: self.later.then_some(last.id) })
    }

    pub fn available(&self, edge: Edge) -> bool {
        (edge == Edge::Older && self.built > 0) || self.cursor(edge).is_some()
    }

    pub fn cursor(&self, edge: Edge) -> Option<i64> {
        match edge {
            Edge::Older => self.earlier.and(self.entries.first()),
            Edge::Newer => self.entries.last().filter(|_| self.later),
        }.map(|entry| entry.id)
    }

    /// [page], read again from the first exchange held, as [rows]: where its rows past those held start,
    /// if what's held is as it was, and it's held as it is now. None if what's held changed.
    pub fn grow(&mut self, page: Page, rows: Vec<(i64, Row)>) -> Option<usize> {
        let held = self.rows.len();
        if rows.len() < held || rows[..held] != self.rows[..] || page.earlier != self.earlier {
            return None;
        }
        (self.entries, self.later, self.rows) = (page.entries, page.later, rows);
        Some(held)
    }

    /// Holds [page], read just before those held, as [rows] (none built), first.
    pub fn prepend(&mut self, page: Page, rows: Vec<(i64, Row)>) {
        self.built += rows.len();
        self.rows.splice(0..0, rows);
        self.earlier = page.earlier;
        self.entries.splice(0..0, page.entries);
    }

    /// Holds [page], read just after those held, as [rows] (none built), last: where its rows start.
    pub fn append(&mut self, page: Page, rows: Vec<(i64, Row)>) -> usize {
        let at = self.rows.len();
        self.rows.extend(rows);
        self.later = page.later;
        self.entries.extend(page.entries);
        at
    }

    /// Lets go of the latest exchanges held past [kept]: the widgets they had.
    pub fn trim_end(&mut self, kept: usize) -> Vec<gtk::Widget> {
        let mut gone = Vec::new();
        while self.entries.len() > kept {
            let last = self.entries.pop().expect("more than kept").id;
            self.later = true;
            while self.rows.last().is_some_and(|(id, _)| *id == last) {
                self.rows.pop();
                if self.rows.len() >= self.built {
                    gone.extend(self.widgets.pop().flatten());
                }
            }
            self.built = self.built.min(self.rows.len());
        }
        gone
    }

    /// Lets go of the earliest exchanges held past [kept]: the widgets they had.
    pub fn trim_start(&mut self, kept: usize) -> Vec<gtk::Widget> {
        let mut gone = Vec::new();
        while self.entries.len() > kept {
            let first = self.entries.remove(0);
            self.earlier = Some(first.time);
            let rows = self.rows.iter().take_while(|(id, _)| *id == first.id).count();
            self.rows.drain(..rows);
            let unbuilt = rows.min(self.built);
            self.built -= unbuilt;
            gone.extend(self.widgets.drain(..rows - unbuilt).flatten());
        }
        gone
    }

    /// The exchange [exchange]'s details are [details] now.
    pub fn change_details(&mut self, exchange: i64, details: &str) {
        for entry in self.entries.iter_mut().filter(|entry| entry.id == exchange) {
            entry.details = details.into();
        }
        for (_, row) in self.rows.iter_mut() {
            if let Row::Details(text, at) = row && *at == exchange {
                *text = details.into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: i64) -> Entry {
        Entry { id, details: "{}".into(), ..Entry::exchange(id as f64 * 60.0, &format!("m{id}"), "ok", "", "s") }
    }

    /// The exchanges [ids], the one before them at [earlier], with [later] after.
    fn page(ids: std::ops::RangeInclusive<i64>, earlier: Option<f64>, later: bool) -> (Page, Vec<(i64, Row)>) {
        let entries: Vec<Entry> = ids.map(entry).collect();
        let rows = entries.iter().flat_map(|e| [(e.id, Row::Said(e.said.clone())), (e.id, Row::Details(e.details.clone(), e.id))]).collect();
        (Page { entries, earlier, later }, rows)
    }

    /// A window of [ids], its last [built] rows built.
    fn window(ids: std::ops::RangeInclusive<i64>, earlier: Option<f64>, later: bool, built: usize) -> Window {
        let (page, rows) = page(ids, earlier, later);
        let mut window = Window::new("s".into(), page, rows);
        window.built -= built;
        window.widgets = (0..built).map(|_| None).collect();
        window
    }

    #[test]
    fn unbuilt_rows_are_available_even_without_a_previous_page() {
        let held = window(1..=3, None, false, 2);
        assert_eq!(held.cursor(Edge::Older), None);
        assert!(held.available(Edge::Older));
        assert!(!held.available(Edge::Newer));
        assert!(!window(1..=3, None, false, 6).available(Edge::Older));
    }

    fn ids(window: &Window) -> Vec<i64> {
        window.entries.iter().map(|e| e.id).collect()
    }

    #[test]
    fn scrolled_up_past_what_it_keeps_it_lets_the_latest_go() {
        let mut window = window(4..=6, Some(180.0), false, 6);
        let (older, rows) = page(1..=3, None, true);

        window.prepend(older, rows);
        window.trim_end(4);

        assert_eq!(ids(&window), [1, 2, 3, 4]);
        assert_eq!((window.cursor(Edge::Older), window.cursor(Edge::Newer)), (None, Some(4)));
        assert_eq!((window.rows.len(), window.built, window.widgets.len()), (8, 6, 2));
        assert_eq!(window.span(), Some(Span { session: "s".into(), from: 1, to: Some(4) }));
    }

    #[test]
    fn scrolled_back_down_it_reads_the_latest_again_and_lets_the_earliest_go() {
        let mut window = window(1..=4, None, true, 4);
        let (newer, rows) = page(5..=6, Some(240.0), false);

        let at = window.append(newer, rows);
        window.widgets.extend(window.rows[at..].iter().map(|_| None));
        window.trim_start(4);

        assert_eq!(ids(&window), [3, 4, 5, 6]);
        assert_eq!((window.cursor(Edge::Older), window.cursor(Edge::Newer), window.earlier), (Some(3), None, Some(120.0)));
        assert_eq!((window.rows.len(), window.built, window.widgets.len()), (8, 0, 8));
        assert_eq!(window.span(), Some(Span { session: "s".into(), from: 3, to: None }));
    }

    #[test]
    fn read_again_it_grows_only_if_what_it_holds_is_as_it_was() {
        let mut window = window(2..=3, Some(60.0), false, 4);

        let (grown, rows) = page(2..=4, Some(60.0), false);
        assert_eq!(window.grow(grown, rows), Some(4));
        assert_eq!(ids(&window), [2, 3, 4]);

        let (mut changed, mut rows) = page(2..=4, Some(60.0), false);
        changed.entries[0].details = "{\"done\":true}".into();
        rows[1].1 = Row::Details(changed.entries[0].details.clone(), 2);
        assert_eq!(window.grow(changed, rows), None);
        assert_eq!(ids(&window), [2, 3, 4]);
    }

    #[test]
    fn an_edit_changes_its_exchange_wherever_it_is_held() {
        let mut window = window(1..=3, None, false, 2);

        window.change_details(1, "{\"done\":true}");

        assert_eq!(window.entries[0].details, "{\"done\":true}");
        assert_eq!(window.rows[1].1, Row::Details("{\"done\":true}".into(), 1));
        assert_eq!(window.rows[3].1, Row::Details("{}".into(), 2));
    }
}
