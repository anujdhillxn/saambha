//! Which of the components drawn in a container are drawn on as which of those to show there instead.

use std::collections::{HashMap, VecDeque};
use std::mem::{Discriminant, discriminant};

use json_blocks::{Chart, Component, Direction, Item};

/// What a container holds: a component, or a list's item that's only text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Child<'a> {
    Text(&'a str),
    Component(&'a Component),
}

/// What tells a child from its siblings: its kind, its id, and what it's called if it has none.
type Key<'a> = (Option<Discriminant<Component>>, Option<&'a str>, &'a str);
type KeyOf = fn(Child) -> Key;
type Fits = fn(Child, Child) -> bool;

impl<'a> Child<'a> {
    fn kind(self) -> Key<'a> {
        let Child::Component(component) = self else { return (None, None, "") };
        if let Component::Framed(framed) = component {
            return Child::Component(&framed.component).kind();
        }
        let id = match component {
            Component::Check(check) => check.id.as_deref(),
            Component::Card { id, .. } | Component::Input { id, .. } | Component::Select { id, .. } | Component::Choices { id, .. } => id.as_deref(),
            _ => None,
        };
        let kind = match component {
            // Drawn as the same widget, so that what's in it keeps the focus as one becomes the other.
            Component::Grid { .. } => discriminant(&Component::Stack { direction: Direction::Vertical, children: Vec::new() }),
            _ => discriminant(component),
        };
        (Some(kind), id, "")
    }

    fn named(self) -> Key<'a> {
        let (kind, id, _) = self.kind();
        let name = match self {
            Child::Text(text) => text,
            Child::Component(Component::Framed(framed)) => return Child::Component(&framed.component).named(),
            Child::Component(Component::Text { text } | Component::Badge { text, .. }) => text,
            Child::Component(Component::Check(check)) => &check.text,
            Child::Component(Component::Card { title, .. } | Component::Chart(Chart { title, .. })) => title,
            Child::Component(Component::Button { label, .. }) => label,
            Child::Component(Component::Input { placeholder, .. }) => placeholder.as_deref().unwrap_or_default(),
            _ => "",
        };
        (kind, id, if id.is_some() { "" } else { name })
    }

    /// Whether what it's drawn as can show another of its kind; the others are drawn again whole.
    fn changes(self) -> bool {
        !matches!(self, Child::Component(Component::Fields { .. } | Component::Choices { .. }
            | Component::Image { .. } | Component::Slot(_) | Component::Skeleton | Component::Failed { .. }))
    }

    fn is_framed(self) -> bool {
        matches!(self, Child::Component(Component::Framed(_)))
    }

    /// A table's headings, which its rows are drawn under.
    fn columns(self) -> Option<&'a [json_blocks::Column]> {
        if let Child::Component(Component::Table { columns, .. }) = self { Some(columns) } else { None }
    }

    /// Whether what [self] is drawn as can come to show [new].
    pub fn becomes(self, new: Child) -> bool {
        self == new || self.is_framed() == new.is_framed() && self.changes() && self.kind() == new.kind() && self.columns() == new.columns()
    }
}

/// What the container [component] holds, by the index in its path.
pub fn children(component: &Component) -> Vec<Child<'_>> {
    match component {
        Component::Grid { children, .. } | Component::Stack { children, .. } | Component::Card { children, .. } => children.iter().map(Child::Component).collect(),
        Component::List { items } => items.iter().map(|item| match item {
            Item::Text(text) => Child::Text(text),
            Item::Component(component) => Child::Component(component),
        }).collect(),
        _ => Vec::new(),
    }
}

/// For each of the [new] rows of a table, the index of the one of [was] it stands for, if any: the first left with
/// the same first cell.
pub fn reuse_rows(was: &[Vec<json_blocks::TableCell>], new: &[Vec<json_blocks::TableCell>]) -> Vec<Option<usize>> {
    let mut left: HashMap<Option<&json_blocks::TableCell>, VecDeque<usize>> = HashMap::new();
    for (at, row) in was.iter().enumerate() {
        left.entry(row.first()).or_default().push_back(at);
    }
    new.iter().map(|row| left.get_mut(&row.first())?.pop_front()).collect()
}

/// For each of [new], the index of the one of [was] whose widgets come to show it, if any: the same one if
/// it's there, wherever it is, else the one it's called the same as, else the first left of its kind.
pub fn reuse(was: &[Child], new: &[Child]) -> Vec<Option<usize>> {
    let mut from = vec![None; new.len()];
    let mut taken = vec![false; was.len()];
    let (named, kind): (KeyOf, KeyOf) = (|child| child.named(), |child| child.kind());
    let (identical, becomes): (Fits, Fits) = (|was, new| was == new, |was, new| was.becomes(new));
    for (key, fits) in [(named, identical), (named, becomes), (kind, becomes)] {
        let mut left: HashMap<Key, VecDeque<usize>> = HashMap::new();
        for (at, child) in was.iter().enumerate().filter(|(at, _)| !taken[*at]) {
            left.entry(key(*child)).or_default().push_back(at);
        }
        for (from, child) in from.iter_mut().zip(new).filter(|(from, _)| from.is_none()) {
            let Some(alike) = left.get_mut(&key(*child)) else { continue };
            *from = alike.iter().position(|&at| fits(was[at], *child)).and_then(|i| alike.remove(i));
            if let Some(at) = *from {
                taken[at] = true;
            }
        }
    }
    from
}

#[cfg(test)]
mod tests {
    use json_blocks::saved::from_json;
    use serde_json::{Value, json};

    use super::*;

    fn reused(was: Value, new: Value) -> Vec<Option<usize>> {
        let [was, new] = [was, new].map(|items| from_json(&json!({"type": "list", "items": items}).to_string()).unwrap());
        reuse(&children(&was), &children(&new))
    }

    fn card(title: &str, body: &str) -> Value {
        json!({"type": "card", "title": title, "body": body})
    }

    // COMP-6
    #[test]
    fn the_same_ones_are_kept_wherever_they_go() {
        let [a, b, c] = ["A", "B", "C"].map(|title| card(title, ""));
        assert_eq!(reused(json!([a, b, c]), json!([a, b, c])), [Some(0), Some(1), Some(2)]);
        assert_eq!(reused(json!([a, b, c]), json!([a, c])), [Some(0), Some(2)]);
        assert_eq!(reused(json!([a, b]), json!([c, b, a])), [None, Some(1), Some(0)]);
        assert_eq!(reused(json!([a, a]), json!([a, a, a])), [Some(0), Some(1), None]);
        assert_eq!(reused(json!([]), json!([a])), [None]);
    }

    // COMP-6
    #[test]
    fn a_changed_one_is_drawn_on_as_the_one_its_called_the_same_as_then_by_kind() {
        let input = |id: &str, value: &str| json!({"type": "input", "id": id, "value": value});
        assert_eq!(reused(json!([card("A", "1"), card("B", "1")]), json!([card("B", "2")])), [Some(1)]);
        assert_eq!(reused(json!([card("A 1%", ""), "x"]), json!(["y", card("A 2%", "")])), [Some(1), Some(0)]);
        assert_eq!(reused(json!([input("a", ""), input("b", "")]), json!([input("b", "x"), input("c", "")])), [Some(1), None], "another id is another");
        assert_eq!(reused(json!([card("A", "")]), json!([{"type": "text", "text": "A"}])), [None]);
    }

    // COMP-6
    #[test]
    fn a_stack_and_a_grid_come_to_show_each_other() {
        let [stack, grid] = ["stack", "grid"].map(|kind| json!({"type": kind, "children": [card("A", "")]}));
        assert_eq!(reused(json!([stack]), json!(["x", grid])), [None, Some(0)]);
        assert_eq!(reused(json!([grid]), json!([stack])), [Some(0)]);
        assert_eq!(reused(json!([stack, grid]), json!([grid, stack])), [Some(1), Some(0)]);
    }

    // ART-9
    #[test]
    fn a_framed_one_comes_to_show_a_framed_one_of_its_kind() {
        let text = |text: &str| Component::Text { text: text.into() };
        let framed = |component: Component| Component::Framed(json_blocks::Framed { component: Box::new(component), reloading: false, errors: Vec::new() });
        let becomes = |was: &Component, new: &Component| Child::Component(was).becomes(Child::Component(new));
        assert!(becomes(&framed(text("a")), &framed(text("b"))));
        assert!(!becomes(&framed(text("a")), &text("a")) && !becomes(&framed(Component::Skeleton), &framed(text("a"))));
    }

    // COMP-6
    #[test]
    fn those_drawn_whole_are_kept_only_as_they_are() {
        let [one, two] = ["1", "2"].map(|value| json!({"type": "fields", "fields": {"A": value}}));
        assert_eq!(reused(json!([one]), json!([two])), [None]);
        assert_eq!(reused(json!([one, two]), json!([two])), [Some(1)]);
    }

    // COMP-15
    #[test]
    fn a_table_comes_to_show_one_with_its_columns_row_by_row() {
        let table = |column: &str, cell: &str| json!({"type": "table", "columns": [column], "rows": [[cell]]});
        assert_eq!(reused(json!([table("A", "1"), table("B", "1")]), json!([table("B", "2"), table("C", "1")])), [Some(1), None]);
        let rows = |rows: &[&[&str]]| rows.iter().map(|row| row.iter().map(|cell| json_blocks::TableCell::Text(cell.to_string())).collect()).collect::<Vec<Vec<_>>>();
        assert_eq!(reuse_rows(&rows(&[&["a", "1"], &["b", "1"], &["b", "2"]]), &rows(&[&["b", "3"], &["c", "1"], &["a", "1"], &["b", "2"], &["b", "4"]])),
                   [Some(1), None, Some(0), Some(2), None]);
    }

    // COMP-18
    #[test]
    fn a_chart_comes_to_show_another() {
        let chart = |title: &str, value: u32| json!({"type": "chart", "title": title, "labels": ["a"], "series": [{"name": "x", "values": [value]}]});
        assert_eq!(reused(json!([chart("A", 1), chart("B", 1)]), json!([chart("B", 2), chart("C", 1)])), [Some(1), Some(0)]);
    }
}
