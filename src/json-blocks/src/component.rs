//! The standard components, as serde reads and writes them, and what makes one valid beyond its shape.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::chart::Chart;
use crate::rules::Rules;
use crate::state::State;

/// A standard UI component. Those with children nest any others. The interactive ones (inputs, selects,
/// choices, checks and cards with one) hold a value the message's text can show by their [id] (see State); some
/// trigger an [action], given the values of [inputs], or of every id if it's None (see ActionRegistry).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Component {
    /// Markdown: bold, italics, `code`, links, headings, lists, quotes.
    Text { text: String },
    /// A box to tick done, by its [text] (markdown), if any.
    Check(Check),
    /// A tile: a title (a link if [link]), what it is, its fields, tags, some markdown and more inside.
    /// With a [check], it has its box by the title, and dims while ticked; [id] is that box's.
    Card {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<Box<Check>>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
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
    /// Rows of markdown or numbers under the [columns]' headings.
    Table { columns: Vec<crate::Column>, rows: Vec<Vec<crate::TableCell>> },
    /// Numbers drawn as lines or bars.
    Chart(Chart),
    /// A bulleted list: each item text (markdown) or a component.
    List { items: Vec<Item> },
    /// Names and their values, side by side.
    Fields { fields: BTreeMap<String, String> },
    /// [options] to pick one of, or any of if [multiple], under a question ([text], markdown), sent once
    /// submitted as the user's answer (see saved::answer); [chosen] is what was, kept with them (see
    /// saved::choose).
    Choices {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        multiple: bool,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        chosen: Vec<String>,
    },
    /// A line to type in, starting with [value]; Enter triggers its [action].
    Input {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inputs: Option<Vec<String>>,
    },
    /// [options] one of which is always picked: [value], or else the first.
    Select {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    /// A button that triggers its [action].
    Button {
        label: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inputs: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<Tone>,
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
    /// A place in the message whose component the host puts there: what it makes of a "ref" (see Resolve).
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[serde(rename = "ref")]
    Slot(Slot),
    /// In a draft, the place of a component still to come.
    #[cfg_attr(feature = "schema", schemars(skip))]
    Skeleton,
    /// A layout's component that shows how what it's made of is going (see Layout).
    #[serde(skip)]
    Framed(Framed),
    /// In a layout, the place of a component its data doesn't make: [why].
    #[serde(skip)]
    Failed { why: String },
}

/// A component that can come to be dimmed, or have what went wrong beside it, without being drawn again.
#[derive(Clone, Debug, PartialEq)]
pub struct Framed {
    pub component: Box<Component>,
    /// Whether what it shows is being got again.
    pub reloading: bool,
    pub errors: Vec<String>,
}

/// A component the host can put another in place of, as it's kept (see saved::refill) and as it's drawn
/// (see State::refill), without the rest of the message changing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// Where the host has it from: the host's own, kept as it is.
    #[serde(flatten)]
    pub source: Map<String, Value>,
    /// What's there now, with no slots itself.
    pub snapshot: Box<Component>,
}

/// Something to tick done: ticking it changes [done] in the component itself, as the host keeps it (see
/// saved::set_done), and triggers its [action], as does unticking it. A card's has no [id]: the card does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub done: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum Item {
    Text(String),
    Component(Box<Component>),
}

/// The most columns a grid has: more won't fit a chat.
const MAX_COLUMNS: u32 = 4;

/// The value of choices with [chosen] picked: the options, or, unless any [multiple] can be, the one.
pub fn choice(multiple: bool, chosen: &[String]) -> Value {
    if multiple { chosen.into() } else { chosen.first().cloned().unwrap_or_default().into() }
}

fn two() -> u32 {
    2
}

impl Component {
    /// Whether it makes sense beyond its shape: what serde can't tell.
    pub fn validate(&self, rules: &Rules) -> Result<(), String> {
        self.validate_but_actions()?;
        self.validate_ids()?;
        let mut actions = Vec::new();
        self.each(&mut |c| actions.extend(c.action()));
        if actions.is_empty() {
            return Ok(());
        }
        let registry = (rules.actions)();
        actions.into_iter().try_for_each(|action| registry.check(action))
    }

    /// Whether the cards in it have their ids where they go.
    pub(crate) fn validate_ids(&self) -> Result<(), String> {
        let mut misplaced = None;
        self.each(&mut |c| if let Component::Card { title, check, id, .. } = c
            && check.as_ref().map_or(id.is_some(), |check| check.id.is_some()) {
            misplaced = Some(title);
        });
        misplaced.map_or(Ok(()), |title| Err(format!("the \"id\" of the card {title:?} goes on the card itself, and only with a \"check\"")))
    }

    /// As validate, of a draft, whose actions are still being written.
    pub(crate) fn validate_but_actions(&self) -> Result<(), String> {
        match self {
            Component::Grid { columns, children } => {
                if *columns == 0 || *columns > MAX_COLUMNS {
                    return Err(format!("a grid has {columns} columns: give it 1 to {MAX_COLUMNS}"));
                }
                children.iter().try_for_each(Component::validate_but_actions)
            }
            Component::Table { columns, rows } => {
                if !columns.iter().all(crate::Column::valid) { return Err("invalid table column".into()); }
                if rows.iter().any(|row| columns.iter().zip(row).any(|(column, cell)| !column.accepts(cell))) { return Err("cell does not fit its column".into()); }
                match rows.iter().position(|row| row.len() != columns.len()) {
                    Some(i) => Err(format!("row {} of a table has {} cells, but it has {} columns", i + 1, rows[i].len(), columns.len())),
                    None => Ok(()),
                }
            }
            Component::Chart(chart) => chart.validate(),
            Component::Card { children, .. } | Component::Stack { children, .. } => children.iter().try_for_each(Component::validate_but_actions),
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
            Component::Select { options, .. } if options.is_empty() => Err("a select has no options".into()),
            Component::Select { options, value: Some(value), .. } if !options.contains(value) => {
                Err(format!("the \"value\" of a select, {value:?}, isn't one of its options"))
            }
            Component::List { items } => items.iter().try_for_each(|item| match item {
                Item::Component(c) => c.validate_but_actions(),
                Item::Text(_) => Ok(()),
            }),
            Component::Image { src, .. } if src.trim().is_empty() => Err("an image has an empty \"src\": give a file path or an http(s) URL".into()),
            Component::Button { label, .. } if label.trim().is_empty() => Err("a button has an empty \"label\"".into()),
            _ => Ok(()),
        }
    }

    /// Gives [see] it and all the components in it, a slot's snapshot among them.
    pub(crate) fn each<'a>(&'a self, see: &mut dyn FnMut(&'a Component)) {
        see(self);
        match self {
            Component::Grid { children, .. } | Component::Stack { children, .. } | Component::Card { children, .. } => children.iter().for_each(|c| c.each(see)),
            Component::List { items } => items.iter().for_each(|item| if let Item::Component(c) = item { c.each(see) }),
            Component::Slot(slot) => slot.snapshot.each(see),
            Component::Framed(framed) => framed.component.each(see),
            _ => {}
        }
    }

    /// Its id and the value it starts with, if it's interactive and has one.
    pub(crate) fn state(&self) -> Option<(&str, Value)> {
        let (id, value) = match self {
            Component::Input { id, value, .. } => (id, value.as_deref().unwrap_or_default().into()),
            Component::Check(check) => (&check.id, check.done.into()),
            Component::Card { id, check: Some(check), .. } => (id, check.done.into()),
            Component::Choices { id, multiple, chosen, .. } => (id, choice(*multiple, chosen)),
            Component::Select { id, options, value } => (id, value.as_ref().or(options.first()).cloned().unwrap_or_default().into()),
            _ => return None,
        };
        Some((id.as_deref()?, value))
    }

    /// The name of the action it triggers, if any.
    pub(crate) fn action(&self) -> Option<&str> {
        match self {
            Component::Button { action, .. } => Some(action),
            Component::Input { action, .. } | Component::Check(Check { action, .. }) => action.as_deref(),
            Component::Card { check, .. } => check.as_ref()?.action.as_deref(),
            _ => None,
        }
    }

    /// The ids whose values its action is given: all if None.
    pub(crate) fn inputs(&self) -> Option<&[String]> {
        match self {
            Component::Button { inputs, .. } | Component::Input { inputs, .. } | Component::Check(Check { inputs, .. }) => inputs.as_deref(),
            Component::Card { check, .. } => check.as_ref()?.inputs.as_deref(),
            _ => None,
        }
    }

    /// The component at [path] in it: a slot's children are its snapshot's.
    pub(crate) fn at(&mut self, path: &[usize]) -> Option<&mut Component> {
        path.iter().try_fold(self, |at, &i| match at.shown() {
            Component::Grid { children, .. } | Component::Stack { children, .. } | Component::Card { children, .. } => children.get_mut(i),
            Component::List { items } => match items.get_mut(i)? {
                Item::Component(c) => Some(&mut **c),
                Item::Text(_) => None,
            },
            _ => None,
        })
    }

    /// What's drawn for it: its snapshot, if it's a slot, or what's framed.
    pub(crate) fn shown(&mut self) -> &mut Component {
        match self {
            Component::Slot(slot) => &mut slot.snapshot,
            Component::Framed(framed) => &mut framed.component,
            other => other,
        }
    }

    /// Its check, if it can be ticked.
    pub(crate) fn checkbox_mut(&mut self) -> Option<&mut Check> {
        match self {
            Component::Check(check) => Some(check),
            Component::Card { check, .. } => check.as_deref_mut(),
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
            Component::Table { columns, rows } => {
                let headings = columns.iter().map(crate::Column::name).collect::<Vec<_>>().join(" | ");
                std::iter::once(headings).chain(rows.iter().map(|row| {
                    columns.iter().zip(row).map(|(col, cell)| col.write(cell)).collect::<Vec<_>>().join(" | ")
                })).collect()
            }
            Component::Chart(chart) => vec![chart.title.clone(), chart.description()],
            Component::List { items } => items.iter().map(|item| match item {
                Item::Text(text) => format!("- {text}"),
                Item::Component(c) => format!("- {}", c.text()),
            }).collect(),
            Component::Fields { fields: f } => fields(f),
            Component::Badge { text, .. } => vec![text.clone()],
            Component::Input { value, placeholder, .. } => [value, placeholder].into_iter().flatten().find(|s| !s.is_empty()).cloned().into_iter().collect(),
            Component::Button { label, .. } => vec![format!("[{label}]")],
            Component::Image { src, alt, caption } => vec![[caption, alt].into_iter().find(|s| !s.is_empty()).unwrap_or(src).clone()],
            Component::Choices { text, options, chosen, .. } => std::iter::once(text.clone()).filter(|t| !t.is_empty())
                .chain(options.iter().enumerate().map(|(i, o)| format!("{}. {o}{}", i + 1, if chosen.contains(o) { " (chosen)" } else { "" })))
                .collect(),
            Component::Select { options, value, .. } => value.as_ref().or(options.first()).cloned().into_iter().collect(),
            Component::Slot(slot) => vec![slot.snapshot.text()],
            Component::Framed(framed) => std::iter::once(framed.component.text()).chain(framed.errors.iter().cloned()).collect(),
            Component::Failed { why } => vec![why.clone()],
            Component::Skeleton => Vec::new(),
        };
        joined(parts, "\n")
    }

    /// It as markdown to paste elsewhere: its text as it was written, a table as a markdown table, and anything
    /// else as the text it shows, in the order it's read.
    pub fn markdown(&self) -> String {
        self.written(&State::new(self))
    }

    /// As markdown, with the values of [state] in the text that shows them.
    fn written(&self, state: &State) -> String {
        let list = |children: &[Component]| children.iter().map(|c| c.written(state)).collect::<Vec<_>>();
        match self {
            Component::Text { text } | Component::Badge { text, .. } => state.fill(text),
            Component::Check(_) => state.fill(&self.text()),
            Component::Card { title, check, subtitle, link, fields, tags, body, children, .. } => {
                let title = state.fill(title);
                let title = if link.is_empty() { title } else { format!("[{title}]({link})") };
                let done = check.as_ref().map_or("", |check| if check.done { "[x] " } else { "[ ] " });
                let mut head = vec![format!("{done}{title}"), state.fill(subtitle), tags.join(", ")];
                head.extend(fields.iter().map(|(name, value)| format!("{name}: {value}")));
                joined([joined(head, "\n"), state.fill(body)].into_iter().chain(list(children)), "\n\n")
            }
            Component::Grid { children, .. } | Component::Stack { children, .. } => joined(list(children), "\n\n"),
            Component::Table { columns, rows } => {
                let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
                let cell = |text: &str| text.replace('|', "\\|").split_whitespace().collect::<Vec<_>>().join(" ");
                let headings = line(columns.iter().map(|column| cell(column.name())).collect());
                let under = line(columns.iter().map(|_| "---".into()).collect());
                let rows = rows.iter().map(|row| line(columns.iter().zip(row).map(|(column, value)| cell(&column.write(value))).collect()));
                joined([headings, under].into_iter().chain(rows), "\n")
            }
            Component::List { items } => joined(items.iter().map(|item| match item {
                Item::Text(text) => format!("- {}", state.fill(text)),
                Item::Component(c) => format!("- {}", c.written(state).replace('\n', "\n  ")),
            }), "\n"),
            Component::Button { label, .. } => label.clone(),
            Component::Image { alt, caption, .. } => state.fill(if caption.is_empty() { alt } else { caption }),
            Component::Slot(slot) => slot.snapshot.written(state),
            Component::Framed(framed) => joined(std::iter::once(framed.component.written(state)).chain(framed.errors.iter().cloned()), "\n"),
            _ => self.text(),
        }
    }
}

/// [parts] that say something, with [between] them.
fn joined(parts: impl IntoIterator<Item = String>, between: &str) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(between)
}

#[cfg(test)]
mod tests {
    use crate::saved::as_text;
    use crate::testing::kept;

    #[test]
    fn tables_keep_numbers_and_reject_mismatches() {
        let table = r#"{"type":"table","columns":["A",{"name":"B","format":{"prefix":"$"}}],"rows":[["x",null],["y",{"value":2,"format":{"decimals":1}}]]}"#;
        let saved = kept(table).unwrap();
        assert_eq!(as_text(&saved), "A | B\nx | –\ny | $2.0");
        for bad in [r#"{"decimals":11}"#, r#"{"unknown":1}"#, r#"{"signed":1}"#] {
            assert!(kept(&table.replace(r#"{"prefix":"$"}"#, bad)).is_err());
        }
        assert!(kept(r#"{"type":"table","columns":[{"name":"A","flash":true}],"rows":[]}"#).is_err());
        assert!(kept(&table.replace("null", r#""x""#)).is_err());
        assert!(kept(&table.replace(r#""x""#, "1")).is_err());
    }

    // CHAT-40
    #[test]
    fn markdown_keeps_text_as_written_and_tables_as_tables() {
        let message = r#"{"type":"stack","children":[
            {"type":"text","text":"**Picks** for $who:"},
            {"type":"input","id":"who","value":"Ann"},
            {"type":"table","columns":["Role","Pay | year"],"rows":[["SWE\nlead","a|b"]]},
            {"type":"card","title":"Acme","link":"https://a.example","subtitle":"London","tags":["new"],"fields":{"Pay":"$1"},"body":"A *body*",
             "children":[{"type":"button","label":"Apply","action":"jobs.apply"}]},
            {"type":"list","items":["one",{"type":"table","columns":["A"],"rows":[["1"]]}]},
            {"type":"image","src":"~/a.png","caption":"Mine"}]}"#;

        let markdown = crate::saved::from_json(message).unwrap().markdown();

        assert_eq!(markdown, "**Picks** for Ann:\n\nAnn\n\n| Role | Pay \\| year |\n| --- | --- |\n| SWE lead | a\\|b |\n\n\
                              [Acme](https://a.example)\nLondon\nnew\nPay: $1\n\nA *body*\n\nApply\n\n\
                              - one\n- | A |\n  | --- |\n  | 1 |\n\nMine");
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
    fn choices_need_options_each_once_and_nothing_chosen() {
        assert!(kept(r#"{"type": "choices", "options": []}"#).unwrap_err().contains("no options"));
        assert!(kept(r#"{"type": "choices", "options": ["A", "A"]}"#).unwrap_err().contains("\"A\" twice"));
        assert!(kept(r#"{"type": "choices", "options": ["A"], "chosen": ["A"]}"#).unwrap_err().contains("start with nothing chosen"));
        assert!(kept(r#"{"type": "choices", "text": "Which?", "options": ["A", "B"]}"#).is_ok());
    }

    // COMP-13
    #[test]
    fn a_select_needs_options_with_its_value_among_them() {
        assert!(kept(r#"{"type": "select", "options": []}"#).unwrap_err().contains("no options"));
        assert!(kept(r#"{"type": "select", "options": ["A"], "value": "B"}"#).unwrap_err().contains("\"B\", isn't one of its options"));
        assert_eq!(as_text(&kept(r#"{"type": "select", "id": "s", "options": ["A", "B"], "value": "B"}"#).unwrap()), "B");
        assert_eq!(as_text(&kept(r#"{"type": "select", "options": ["A", "B"]}"#).unwrap()), "A");
    }

    // COMP-14
    #[test]
    fn a_reply_has_nothing_of_a_layout() {
        for rest in [r#""each": "a", "template": {"type": "text", "text": "x"}"#, r#""children": [], "search": "$q""#,
                     r#""children": [], "empty": {"type": "text", "text": "x"}"#, r#""children": [], "when": "$q""#] {
            assert!(everywhere(&format!(r#"{{"type": "stack", {rest}}}"#)).iter().all(|written| kept(written).is_err()), "{rest}");
        }
    }

    /// [component] everywhere one can be.
    fn everywhere(component: &str) -> [String; 6] {
        [component.to_string(), format!(r#"{{"type": "stack", "children": [{component}]}}"#),
         format!(r#"{{"type": "card", "title": "T", "children": [{component}]}}"#), format!(r#"{{"type": "grid", "children": [{component}]}}"#),
         format!(r#"{{"type": "list", "items": [{component}]}}"#), format!(r#"[{{"children": [{component}]}}]"#)]
    }

    // COMP-7
    #[test]
    fn a_button_needs_a_label_and_an_action_and_an_input_nothing() {
        for (component, wrong) in [
            (r#"{"type": "input"}"#, None),
            (r#"{"type": "input", "id": "name", "value": "Ada", "placeholder": "Name", "action": "jobs.mark", "inputs": ["name"]}"#, None),
            (r#"{"type": "button", "label": "Go", "action": "jobs.mark", "inputs": [], "tone": "warn"}"#, None),
            (r#"{"type": "button", "label": " ", "action": "jobs.mark"}"#, Some("empty \"label\"")),
            (r#"{"type": "button", "label": "Go", "action": ""}"#, Some("the action \"\" isn't registered")),
            (r#"{"type": "button", "label": "Go"}"#, Some("missing field `action`")),
            (r#"{"type": "button", "action": "jobs.mark"}"#, Some("missing field `label`")),
            (r#"{"type": "button", "label": "Go", "action": "jobs.mark", "tone": "loud"}"#, Some("unknown variant `loud`")),
        ] {
            for written in everywhere(component) {
                match (kept(&written), wrong) {
                    (Ok(_), None) => {}
                    (Err(why), Some(wrong)) if why.contains(wrong) || why.contains("untagged enum Item") => {}
                    (other, _) => panic!("{written}: {other:?}"),
                }
            }
        }
        assert_eq!(as_text(&kept(r#"{"type": "input", "value": "Ada", "placeholder": "Name"}"#).unwrap()), "Ada");
        assert_eq!(as_text(&kept(r#"{"type": "button", "label": "Go", "action": "jobs.mark"}"#).unwrap()), "[Go]");
    }

    // COMP-9
    #[test]
    fn an_inputs_json_has_the_value_and_placeholder_it_was_given_if_any() {
        for value in ["", r#","value":"""#, r#","value":"Ada""#] {
            for placeholder in ["", r#","placeholder":"""#, r#","placeholder":"Name""#] {
                let input = format!(r#"{{"type":"input"{value}{placeholder}}}"#);
                assert_eq!(kept(&input).unwrap(), input);
            }
        }
        assert_eq!(as_text(r#"{"type":"input","value":"","placeholder":"Name"}"#), "Name");
    }

    // COMP-9
    #[test]
    fn a_buttons_json_has_the_tone_it_was_given_if_any() {
        for tone in ["", r#","tone":"neutral""#, r#","tone":"good""#] {
            let button = format!(r#"{{"type":"button","label":"Go","action":"jobs.mark"{tone}}}"#);
            assert_eq!(kept(&button).unwrap(), button);
        }
    }

    // COMP-9
    #[test]
    fn an_action_must_be_registered_wherever_it_is() {
        for (action, registered) in [("jobs.mark", true), ("jobs.sweep", false)] {
            for component in [format!(r#"{{"type": "input", "action": "{action}"}}"#), format!(r#"{{"type": "button", "label": "Go", "action": "{action}"}}"#),
                format!(r#"{{"type": "check", "done": false, "action": "{action}"}}"#),
                format!(r#"{{"type": "card", "title": "A", "check": {{"done": false, "action": "{action}"}}}}"#)] {
                for written in everywhere(&component) {
                    assert_eq!(kept(&written).err(), (!registered).then(|| "the action \"jobs.sweep\" isn't registered: there's jobs.mark".to_string()), "{written}");
                }
            }
        }
    }

    // COMP-9
    #[test]
    fn a_cards_action_goes_in_its_check_and_its_id_on_the_card() {
        for (card, wrong) in [
            (r#"{"type": "card", "title": "A", "id": "a", "check": {"done": false, "action": "jobs.mark", "inputs": ["a"]}}"#, None),
            (r#"{"type": "card", "title": "A", "check": {"done": false}, "action": "jobs.mark"}"#, Some("unknown field `action`")),
            (r#"{"type": "card", "title": "A", "check": {"done": false}, "inputs": []}"#, Some("unknown field `inputs`")),
            (r#"{"type": "card", "title": "A", "id": "a"}"#, Some("goes on the card itself, and only with a \"check\"")),
            (r#"{"type": "card", "title": "A", "check": {"done": false, "id": "a"}}"#, Some("goes on the card itself, and only with a \"check\"")),
        ] {
            match (kept(card), wrong) {
                (Ok(_), None) => {}
                (Err(why), Some(wrong)) if why.contains(wrong) => {}
                (other, _) => panic!("{card}: {other:?}"),
            }
        }
    }

    // COMP-9
    #[test]
    fn a_check_has_no_on_done() {
        for check in [r#"{"type": "check", "done": false, "on_done": ["mark"]}"#, r#"{"type": "check", "done": false, "on_done": []}"#,
                      r#"{"type": "card", "title": "A", "check": {"done": false, "on_done": ["mark"]}}"#] {
            assert!(kept(check).unwrap_err().contains("unknown field `on_done`"), "{check}");
            assert!(everywhere(check).iter().all(|written| kept(written).is_err()), "{check}");
        }
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert!(kept(r#"{"type": "carousel"}"#).unwrap_err().contains("unknown variant `carousel`"));
        assert!(kept(r#"{"type": "card"}"#).unwrap_err().contains("missing field `title`"));
        assert!(kept(r#"{"type": "check", "text": "x"}"#).unwrap_err().contains("missing field `done`"));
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
