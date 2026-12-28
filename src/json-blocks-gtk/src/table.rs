//! A grid of headings over rows of cells, whose rows keep their widgets as they come, go and move.

use std::cmp::Ordering;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;
use json_blocks::{Column, TableCell};

use crate::markdown;
use crate::node::{Cursor, Words, detach, place_in};
use crate::reuse::reuse_rows;
use crate::whole::glib_escape;

pub struct Table {
    pub widget: gtk::Grid,
    headings: Vec<Words>,
    rows: Vec<Vec<Words>>,
    alignments: Vec<gtk::Justification>,
}

impl Table {
    pub fn new(alignments: Vec<gtk::Justification>) -> Table {
        let widget = gtk::Grid::builder().overflow(gtk::Overflow::Hidden).css_classes(["ui-table"]).build();
        let headings = cells("ui-heading", &alignments);
        Table { widget, headings, rows: Vec::new(), alignments }
    }

    pub fn alignments(&self) -> &[gtk::Justification] {
        &self.alignments
    }

    pub fn head(&self, headings: impl IntoIterator<Item = String>) {
        for (words, heading) in self.headings.iter().zip(headings) {
            words.set(&heading);
        }
    }

    pub fn show_cells(&mut self, was: &[Vec<TableCell>], new: &[Vec<TableCell>], columns: &[Column], flash_ms: u64) {
        let from = self.show_rows(was, new, |cell, column| match cell {
            TableCell::Text(text) => markdown::to_pango(text),
            _ => glib_escape(&columns[column].write(cell)),
        });
        for ((cells, row), from) in self.rows.iter().zip(new).zip(from) {
            let Some(from) = from else { continue };
            for (((cell, column), old), new) in cells.iter().zip(columns).zip(&was[from]).zip(row).filter(|((_, old), new)| old != new) {
                flash(cell, column.change(old, new), flash_ms);
            }
        }
    }

    /// A row that stands for an earlier one keeps its cells, so that what's selected in them stays. The earlier
    /// ones' indices are returned for the caller to tell which values changed.
    pub fn show_rows<T: Eq + std::hash::Hash>(&mut self, was: &[Vec<T>], new: &[Vec<T>], markup: impl Fn(&T, usize) -> String) -> Vec<Option<usize>> {
        let from = reuse_rows(was, new);
        let mut held: Vec<_> = self.rows.drain(..).map(Some).collect();
        self.rows = from.iter().map(|from| from.and_then(|from| held[from].take()).unwrap_or_else(|| cells("ui-cell", &self.alignments))).collect();
        for cell in held.into_iter().flatten().flatten() {
            detach(cell.label.upcast_ref());
        }
        for (cells, row) in self.rows.iter().zip(new) {
            for (column, (cell, value)) in cells.iter().zip(row).enumerate() {
                cell.set(&markup(value, column));
            }
        }
        self.place();
        from
    }

    fn place(&self) {
        let table = self.widget.upcast_ref();
        let mut at = Cursor { within: table, last: None };
        for (y, row) in std::iter::once(&self.headings).chain(&self.rows).enumerate() {
            for (x, Words { label, .. }) in row.iter().enumerate() {
                at.put(label.upcast_ref());
                place_in(table, label.upcast_ref(), x as i32, y as i32);
                // Each cell draws the lines on its right and below; the outline closes the last ones.
                for (class, last) in [("last-column", x + 1 == row.len()), ("last-row", y == self.rows.len())] {
                    if last { label.add_css_class(class) } else { label.remove_css_class(class) }
                }
            }
        }
    }
}

fn cells(class: &str, alignments: &[gtk::Justification]) -> Vec<Words> {
    alignments.iter().map(|alignment| {
        let words = Words::new(class);
        words.label.set_yalign(0.0);
        words.label.set_xalign(match alignment {
            gtk::Justification::Right => 1.0,
            gtk::Justification::Center => 0.5,
            _ => 0.0,
        });
        // The lines it wraps over, which xalign moves only as one.
        words.label.set_justify(*alignment);
        words
    }).collect()
}

fn flash(cell: &Words, change: Option<Ordering>, ms: u64) {
    let label = &cell.label;
    let current = cell.version.next();
    let fade = if label.has_css_class("fade-a") { "fade-b" } else { "fade-a" };
    for class in ["rise", "fall", "fade-a", "fade-b"] {
        label.remove_css_class(class);
    }
    let colour = match change {
        Some(Ordering::Greater) => "rise",
        Some(Ordering::Less) => "fall",
        _ => return,
    };
    label.add_css_class(colour);
    if label.settings().is_gtk_enable_animations() {
        label.add_css_class(fade);
    }
    let weak = label.downgrade();
    glib::timeout_add_local_once(Duration::from_millis(ms), move || {
        if let Some(label) = weak.upgrade().filter(|_| current()) {
            label.remove_css_class(colour);
            label.remove_css_class(fade);
        }
    });
}
