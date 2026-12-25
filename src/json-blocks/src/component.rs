//! The standard components, as serde reads and writes them, and what makes one valid beyond its shape.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::refs::Rules;

/// A standard UI component. Those with children nest any others.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Component {
    /// Markdown: bold, italics, `code`, links, headings, lists, quotes.
    Text { text: String },
    /// A box to tick done, by its [text] (markdown), if any.
    Check(Check),
    /// A tile: a title (a link if [link]), what it is, its fields, tags, some markdown and more inside.
    /// With a [check], it has its box by the title, and dims while ticked.
    Card {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<Check>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        subtitle: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        link: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        fields: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        body: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        children: Vec<Component>,
    },
    /// [children] in rows of [columns].
    Grid {
        #[serde(default = "two")]
        columns: u32,
        children: Vec<Component>,
    },
    /// [children] one under the other, or side by side if [direction] is "horizontal".
    Stack {
        #[serde(default)]
        direction: Direction,
        children: Vec<Component>,
    },
    /// Rows of cells (markdown) under the [columns]' headings.
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    /// A bulleted list: each item text (markdown) or a component.
    List { items: Vec<Item> },
    /// Names and their values, side by side.
    Fields { fields: BTreeMap<String, String> },
    /// [options] to pick one of, or any of if [multiple], under a question ([text], markdown), sent once
    /// submitted as the user's answer (see saved::answer); [chosen] is what was, kept with them (see
    /// saved::choose).
    Choices {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        multiple: bool,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chosen: Vec<String>,
    },
    /// A small coloured label.
    Badge {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    /// A picture from a file ([src], `~` for home) or an http(s) URL, with [alt] for who can't see it and
    /// a [caption] under it.
    Image {
        src: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        alt: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        caption: String,
    },
    /// What the file at [path] holds, followed while it's shown (see live): [snapshot] is what it last
    /// validly held, when it was last [modified] (see refs::modified). Written with only the path and "live".
    #[schemars(skip)]
    Ref { path: String, live: bool, modified: u64, snapshot: Box<Component> },
    /// In a draft, the place of a component still to come.
    #[schemars(skip)]
    Skeleton,
}

/// Something to tick done: ticking it changes [done] in the component itself, as the host keeps it (see
/// saved::set_done). [on_done] is a command for the host to run, if given, each time it's ticked or
/// unticked, if its rules allow it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub done: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_done: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Item {
    Text(String),
    Component(Component),
}

/// The most columns a grid has: more won't fit a chat.
const MAX_COLUMNS: u32 = 4;

fn two() -> u32 {
    2
}

impl Check {
    fn validate(&self, rules: &Rules) -> Result<(), String> {
        if self.on_done.is_empty() { Ok(()) } else { (rules.on_done)(&self.on_done) }
    }
}

impl Component {
    /// Whether it makes sense beyond its shape: what serde can't tell.
    pub fn validate(&self, rules: &Rules) -> Result<(), String> {
        match self {
            Component::Grid { columns, children } => {
                if *columns == 0 || *columns > MAX_COLUMNS {
                    return Err(format!("a grid has {columns} columns: give it 1 to {MAX_COLUMNS}"));
                }
                children.iter().try_for_each(|c| c.validate(rules))
            }
            Component::Table { columns, rows } => {
                match rows.iter().position(|row| row.len() != columns.len()) {
                    Some(i) => Err(format!("row {} of a table has {} cells, but it has {} columns", i + 1, rows[i].len(), columns.len())),
                    None => Ok(()),
                }
            }
            Component::Check(check) => check.validate(rules),
            Component::Card { check, children, .. } => {
                check.iter().try_for_each(|c| c.validate(rules))?;
                children.iter().try_for_each(|c| c.validate(rules))
            }
            Component::Stack { children, .. } => children.iter().try_for_each(|c| c.validate(rules)),
            Component::Choices { options, chosen, .. } => {
                if options.is_empty() {
                    return Err("choices have no options".into());
                }
                if let Some(twice) = options.iter().enumerate().find_map(|(i, o)| options[..i].contains(o).then_some(o)) {
                    return Err(format!("choices have the option {twice:?} twice"));
                }
                if !chosen.is_empty() {
                    return Err("choices start with nothing chosen: \"chosen\" is filled in once the user picks".into());
                }
                Ok(())
            }
            Component::List { items } => items.iter().try_for_each(|item| match item {
                Item::Component(c) => c.validate(rules),
                Item::Text(_) => Ok(()),
            }),
            Component::Image { src, .. } if src.trim().is_empty() => Err("an image has an empty \"src\": give a file path or an http(s) URL".into()),
            _ => Ok(()),
        }
    }

    /// The component at [path] in it: a live ref's children are its snapshot's.
    pub(crate) fn at(&mut self, path: &[usize]) -> Option<&mut Component> {
        path.iter().try_fold(self, |at, &i| match at.shown() {
            Component::Grid { children, .. } | Component::Stack { children, .. } | Component::Card { children, .. } => children.get_mut(i),
            Component::List { items } => match items.get_mut(i)? {
                Item::Component(c) => Some(c),
                Item::Text(_) => None,
            },
            _ => None,
        })
    }

    /// What's drawn for it: its snapshot, if it's a live ref.
    pub(crate) fn shown(&mut self) -> &mut Component {
        match self {
            Component::Ref { snapshot, .. } => snapshot,
            other => other,
        }
    }

    /// Its check, if it can be ticked.
    pub fn checkbox(&self) -> Option<&Check> {
        match self {
            Component::Check(check) | Component::Card { check: Some(check), .. } => Some(check),
            _ => None,
        }
    }

    pub(crate) fn checkbox_mut(&mut self) -> Option<&mut Check> {
        match self {
            Component::Check(check) | Component::Card { check: Some(check), .. } => Some(check),
            _ => None,
        }
    }

    /// It as plain text.
    pub fn text(&self) -> String {
        let fields = |fields: &BTreeMap<String, String>| fields.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>();
        let parts: Vec<String> = match self {
            Component::Text { text } => vec![text.clone()],
            Component::Check(Check { done, text, .. }) => vec![format!("[{}] {text}", if *done { "x" } else { " " })],
            Component::Card { title, subtitle, link, fields: f, tags, body, children, .. } => {
                let mut parts = vec![[title.as_str(), subtitle].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")];
                parts.extend([link.clone(), tags.join(", "), body.clone()]);
                parts.extend(fields(f));
                parts.extend(children.iter().map(Component::text));
                parts
            }
            Component::Grid { children, .. } | Component::Stack { children, .. } => children.iter().map(Component::text).collect(),
            Component::Table { columns, rows } => std::iter::once(columns.join(" | ")).chain(rows.iter().map(|row| row.join(" | "))).collect(),
            Component::List { items } => items.iter().map(|item| match item {
                Item::Text(text) => format!("- {text}"),
                Item::Component(c) => format!("- {}", c.text()),
            }).collect(),
            Component::Fields { fields: f } => fields(f),
            Component::Badge { text, .. } => vec![text.clone()],
            Component::Image { src, alt, caption } => vec![[caption, alt].into_iter().find(|s| !s.is_empty()).unwrap_or(src).clone()],
            Component::Choices { text, options, chosen, .. } => std::iter::once(text.clone()).filter(|t| !t.is_empty())
                .chain(options.iter().enumerate().map(|(i, o)| format!("{}. {o}{}", i + 1, if chosen.contains(o) { " (chosen)" } else { "" })))
                .collect(),
            Component::Ref { snapshot, .. } => vec![snapshot.text()],
            Component::Skeleton => Vec::new(),
        };
        parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use crate::saved::as_text;
    use crate::testing;

    fn kept(written: &str) -> Result<String, String> {
        testing::kept(written, &testing::rules(&[]))
    }

    #[test]
    fn an_image_needs_a_src_wherever_it_is() {
        let image = r#"{"type": "image", "src": "~/a.png", "alt": "A cat", "caption": "Mine"}"#;
        for written in [image.to_string(), format!(r#"{{"type": "stack", "children": [{image}]}}"#),
            format!(r#"{{"type": "card", "title": "T", "children": [{image}]}}"#),
            format!(r#"{{"type": "grid", "children": [{image}]}}"#), format!(r#"{{"type": "list", "items": [{image}]}}"#)] {
            assert!(kept(&written).is_ok(), "{written}");
        }
        assert!(kept(r#"{"type": "image", "src": "https://x.org/a.png"}"#).is_ok());
        assert!(kept(r#"{"type": "list", "items": [{"type": "image", "src": " "}]}"#).unwrap_err().contains("empty \"src\""));
        assert!(kept(r#"{"type": "image", "alt": "A"}"#).is_err());
        assert!(kept(r#"{"type": "image", "src": "a.png", "width": 3}"#).is_err());
        assert_eq!(as_text(&kept(image).unwrap()), "Mine");
    }

    #[test]
    fn an_on_done_is_the_hosts_to_allow_wherever_it_is() {
        for (command, allowed) in [("mark", true), ("rm", false)] {
            let check = format!(r#"{{"done": false, "on_done": ["{command}"]}}"#);
            let card = format!(r#"{{"type": "card", "title": "A", "check": {check}}}"#);
            for written in [card.clone(), format!(r#"{{"type": "card", "title": "B", "children": [{card}]}}"#),
                format!(r#"{{"type": "check", "done": false, "on_done": ["{command}"]}}"#)] {
                assert_eq!(kept(&written).err(), (!allowed).then(|| "not rm".to_string()), "{written}");
            }
        }
        assert!(kept(r#"{"type": "check", "on_done": ["mark"]}"#).unwrap_err().contains("missing field `done`"));
    }

    #[test]
    fn choices_need_options_each_once_and_nothing_chosen() {
        assert!(kept(r#"{"type": "choices", "options": []}"#).unwrap_err().contains("no options"));
        assert!(kept(r#"{"type": "choices", "options": ["A", "A"]}"#).unwrap_err().contains("\"A\" twice"));
        assert!(kept(r#"{"type": "choices", "options": ["A"], "chosen": ["A"]}"#).unwrap_err().contains("start with nothing chosen"));
        assert!(kept(r#"{"type": "choices", "text": "Which?", "options": ["A", "B"]}"#).is_ok());
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert!(kept(r#"{"type": "carousel"}"#).unwrap_err().contains("unknown variant `carousel`"));
        assert!(kept(r#"{"type": "card"}"#).unwrap_err().contains("missing field `title`"));
        assert_eq!(kept(r#"{"type": "table", "columns": ["a", "b"], "rows": [["1", "2"], ["3"]]}"#).unwrap_err(),
                   "row 2 of a table has 1 cells, but it has 2 columns");
        assert_eq!(kept(r#"{"type": "stack", "children": [{"type": "grid", "columns": 9, "children": []}]}"#).unwrap_err(),
                   "a grid has 9 columns: give it 1 to 4");
    }

    #[test]
    fn list_items_are_text_or_components() {
        assert!(kept(r#"{"type": "list", "items": ["one", {"type": "badge", "text": "two", "tone": "good"}]}"#).is_ok());
    }
}
