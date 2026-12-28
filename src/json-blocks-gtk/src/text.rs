//! Markdown as it's drawn: labels, and grids for the tables between them.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::Justification;
use gtk::prelude::*;
use json_blocks::State;
use json_blocks::theme::Spacing;
use pulldown_cmark::Alignment;

use crate::markdown::{self, Block};
use crate::node::{Cursor, Version, Words, detach};
use crate::table::Table;
use crate::whole::column;

pub struct Text {
    pub widget: gtk::Box,
    drawn: Rc<RefCell<Vec<Drawn>>>,
    version: Version,
}

enum Drawn {
    Words(Words),
    Table(Table, Vec<Vec<String>>),
}

impl Text {
    pub fn new(space: &Spacing) -> Text {
        let widget = column(space.s);
        // As its text fills the height it's given, but is no reason for that to grow.
        widget.set_vexpand(false);
        Text { widget, drawn: Rc::default(), version: Version::default() }
    }

    pub fn show(&self, text: &str, state: &State) {
        let drawn = self.drawn.clone();
        self.version.follow(&self.widget, text, state, move |widget, text, state| {
            arrange(&mut drawn.borrow_mut(), widget, markdown::blocks(text, |text| state.fill(text)));
        });
    }
}

fn arrange(drawn: &mut Vec<Drawn>, within: &gtk::Box, blocks: Vec<Block>) {
    let alone = blocks.len() == 1;
    let mut held = std::mem::take(drawn).into_iter();
    let mut at = Cursor { within: within.upcast_ref(), last: None };
    for block in blocks {
        let was = held.next();
        let shown = match block {
            Block::Text(markup) => {
                let words = match was {
                    Some(Drawn::Words(words)) => words,
                    other => {
                        other.iter().for_each(Drawn::detach);
                        Words::new("ui-text")
                    }
                };
                words.set(&markup);
                // Alone, it fills the height it's given, to be centred beside taller components.
                words.label.set_vexpand(alone);
                Drawn::Words(words)
            }
            Block::Table(markdown::Table { alignments, headings, rows }) => {
                let alignments: Vec<_> = alignments.into_iter().map(justification).collect();
                let (mut table, was) = match was {
                    Some(Drawn::Table(table, was)) if table.alignments() == alignments => (table, was),
                    other => {
                        other.iter().for_each(Drawn::detach);
                        (Table::new(alignments), Vec::new())
                    }
                };
                table.head(headings);
                table.show_rows(&was, &rows, |markup, _| markup.clone());
                Drawn::Table(table, rows)
            }
        };
        at.put(shown.widget());
        drawn.push(shown);
    }
    held.for_each(|left| left.detach());
}

impl Drawn {
    fn widget(&self) -> &gtk::Widget {
        match self {
            Drawn::Words(words) => words.label.upcast_ref(),
            Drawn::Table(table, _) => table.widget.upcast_ref(),
        }
    }

    fn detach(&self) {
        detach(self.widget());
    }
}

fn justification(alignment: Alignment) -> Justification {
    match alignment {
        Alignment::None | Alignment::Left => Justification::Left,
        Alignment::Center => Justification::Center,
        Alignment::Right => Justification::Right,
    }
}
