//! The components as widgets. Text in them is markdown. Labels wrap to the width they're given rather than
//! ask for their text's, so a component never widens the view it's in.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{glib, pango};
use gtk::prelude::*;
use serde_json::{Value, json};

use crate::component::{Check, Component, Direction, Item, Tone, choice};
use crate::live::{self, LiveRefs};
use crate::state::State;
use crate::theme::{Spacing, Theme};
use crate::{markdown, tooltip};

/// A check was ticked: its path among the components drawn (see saved::set_done) and whether it's done now.
pub type OnDone = Box<dyn Fn(&[usize], bool)>;
/// Choices were submitted: their path among the components drawn (see saved::choose) and the options chosen.
pub type OnChoose = Box<dyn Fn(&[usize], &[String])>;

/// An action was triggered: its name and what it's given (see Handler).
pub type OnAct = Box<dyn Fn(&str, Value)>;

/// A label's widest, in characters: so it's as wide as it's given, wrapping, rather than as its text.
const WRAPS: i32 = 1;
/// The longest an image's URL may take to download before it's shown as not loaded.
const DOWNLOAD_SECONDS: &str = "30";

/// What components are drawn for: how they look, and what they do when they're used.
pub struct Host {
    pub theme: Theme,
    pub done: OnDone,
    pub choose: OnChoose,
    pub act: OnAct,
    /// Follows the files of live refs while they're drawn. None: they stay as they are.
    pub live: Option<Rc<LiveRefs>>,
}

/// A message while it's drawn.
struct Message {
    host: Rc<Host>,
    /// It as it is now, its checks ticked or not.
    root: RefCell<Component>,
    state: State,
}

impl Message {
    /// The value of what goes by [id], if it has one, is now [value].
    fn set(&self, id: Option<&str>, value: Value) {
        if let Some(id) = id {
            self.state.set(id, value);
        }
    }

    /// The check at [path] is ticked, or not, as [done] says.
    fn tick(&self, path: &[usize], done: bool) {
        if let Some(check) = self.root.borrow_mut().at(path).and_then(|at| at.shown().checkbox_mut()) {
            check.done = done;
        }
    }

    /// The live ref at [path] holds [component] now.
    fn refresh(&self, path: &[usize], component: &Component) {
        if let Some(Component::Ref { snapshot, .. }) = self.root.borrow_mut().at(path) {
            let old = std::mem::replace(&mut **snapshot, component.clone());
            self.state.replace(&old, component);
        }
    }

    /// Triggers the action of the component at [path], if it has one.
    fn act(&self, path: &[usize]) {
        let Some(source) = self.root.borrow_mut().at(path).map(|at| at.shown().clone()) else { return };
        if let Some(action) = source.action() {
            (self.host.act)(action, json!({"action": action, "inputs": self.state.inputs(source.inputs()), "source": source}));
        }
    }
}

/// [component] as a widget, as wide as it's given.
pub fn draw(component: &Component, host: &Rc<Host>) -> gtk::Widget {
    let message = Message { host: host.clone(), root: RefCell::new(component.clone()), state: State::new(component) };
    let root = build(component, &[], &Rc::new(message));
    root.add_css_class("ui");
    root.set_halign(gtk::Align::Fill);
    root.set_hexpand(true);
    root
}

/// [component], at [path] among those drawn.
fn build(component: &Component, path: &[usize], message: &Rc<Message>) -> gtk::Widget {
    let (host, state) = (&message.host, &message.state);
    let space = &host.theme.spacing;
    let child = |i: usize, c: &Component| build(c, &[path, &[i]].concat(), message);
    match component {
        Component::Text { text } => bound(text, "ui-text", rich, state).upcast(),
        Component::Check(check) => {
            let row = gtk::Box::builder().spacing(space.s).css_classes(["ui-check"]).build();
            row.append(&done_box(check, check.id.as_deref(), &row, path, message));
            if !check.text.is_empty() {
                let text = bound(&check.text, "ui-text", rich, state);
                text.set_hexpand(true);
                row.append(&text);
            }
            row.upcast()
        }
        Component::Card { title, check, subtitle, link, fields: f, tags, body, id, children, .. } => {
            let card = column(space.xs);
            card.add_css_class("ui-card");
            let link = glib_escape(link);
            let heading = bound(title, "ui-title", move |title, state| {
                let title = plain(title, state);
                if link.is_empty() { title } else { format!("<a href=\"{link}\">{title}</a>") }
            }, state);
            let top = gtk::Box::builder().spacing(space.s).build();
            top.append(&heading);
            if let Some(check) = check {
                top.append(&done_box(check, id.as_deref(), &card, path, message));
            }
            card.append(&top);
            if !subtitle.is_empty() {
                card.append(&bound(subtitle, "ui-subtitle", plain, state));
            }
            if !tags.is_empty() {
                let row = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(space.xs as u32)
                    .row_spacing(space.xs as u32).max_children_per_line(8).build();
                for tag in tags {
                    row.append(&badge(tag, &Tone::Neutral));
                }
                card.append(&row);
            }
            if !f.is_empty() {
                card.append(&fields(f, space));
            }
            if !body.is_empty() {
                card.append(&bound(body, "ui-text", rich, state));
            }
            for (i, c) in children.iter().enumerate() {
                card.append(&child(i, c));
            }
            card.upcast()
        }
        Component::Grid { columns, children } => {
            let grid = gtk::Grid::builder().column_homogeneous(true).column_spacing(space.s).row_spacing(space.s).hexpand(true).build();
            let columns = (*columns).max(1) as i32;
            for (i, c) in children.iter().enumerate() {
                let widget = child(i, c);
                widget.set_hexpand(true);
                grid.attach(&widget, i as i32 % columns, i as i32 / columns, 1, 1);
            }
            grid.upcast()
        }
        Component::Stack { direction, children } => {
            let horizontal = *direction == Direction::Horizontal;
            let stack = gtk::Box::builder()
                .orientation(if horizontal { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical })
                .spacing(space.s).homogeneous(horizontal).build();
            for (i, c) in children.iter().enumerate() {
                stack.append(&child(i, c));
            }
            stack.upcast()
        }
        Component::Table { columns, rows } => {
            let table = gtk::Grid::builder().overflow(gtk::Overflow::Hidden).css_classes(["ui-table"]).build();
            let cells = std::iter::once(columns.iter().map(|heading| label(&glib_escape(heading), "ui-heading")).collect::<Vec<_>>())
                .chain(rows.iter().map(|row| row.iter().map(|cell| text_label(cell, "ui-cell")).collect()));
            for (y, row) in cells.enumerate() {
                for (x, cell) in row.iter().enumerate() {
                    // Each cell draws the lines on its right and below; the outline closes the last ones.
                    if x + 1 == row.len() {
                        cell.add_css_class("last-column");
                    }
                    if y == rows.len() {
                        cell.add_css_class("last-row");
                    }
                    cell.set_yalign(0.0);
                    table.attach(cell, x as i32, y as i32, 1, 1);
                }
            }
            table.upcast()
        }
        Component::List { items } => {
            let list = column(space.xs);
            for (i, item) in items.iter().enumerate() {
                let row = gtk::Box::builder().spacing(space.s).build();
                row.append(&gtk::Label::builder().label("•").valign(gtk::Align::Start).css_classes(["ui-bullet"]).build());
                let content = match item {
                    Item::Text(text) => text_label(text, "ui-text").upcast(),
                    Item::Component(component) => child(i, component),
                };
                content.set_hexpand(true);
                row.append(&content);
                list.append(&row);
            }
            list.upcast()
        }
        Component::Fields { fields: f } => fields(f, space).upcast(),
        Component::Choices { id, text, multiple, options, chosen } => choices(id.as_deref(), text, *multiple, options, chosen, path, message).upcast(),
        Component::Input { id, value, placeholder, .. } => {
            let value = id.as_deref().and_then(|id| state.text(id)).or_else(|| value.clone()).unwrap_or_default();
            let placeholder = placeholder.as_deref().unwrap_or_default();
            let entry = gtk::Entry::builder().text(value).placeholder_text(placeholder).width_chars(WRAPS).hexpand(true)
                .valign(gtk::Align::Center).css_classes(["ui-input"]).build();
            if !placeholder.is_empty() {
                entry.update_property(&[gtk::accessible::Property::Label(placeholder)]);
            }
            entry.connect_changed(glib::clone!(#[strong] message, #[strong] id, move |entry| message.set(id.as_deref(), entry.text().as_str().into())));
            entry.connect_activate(glib::clone!(#[strong] message, #[to_owned] path, move |_| message.act(&path)));
            entry.upcast()
        }
        Component::Button { label, tone, .. } => {
            let button = gtk::Button::builder().label(label).halign(gtk::Align::Start).valign(gtk::Align::Center)
                .css_classes(["ui-button", tone_class(tone.as_ref().unwrap_or(&Tone::Neutral))]).build();
            // As wide as its label, which wraps if there's less room.
            let label = button.child().and_downcast::<gtk::Label>().expect("a button's label");
            label.set_wrap(true);
            label.set_wrap_mode(pango::WrapMode::WordChar);
            label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
            button.connect_clicked(glib::clone!(#[strong] message, #[to_owned] path, move |_| message.act(&path)));
            button.upcast()
        }
        Component::Badge { text, tone } => {
            let badge = badge(text, tone);
            badge.set_use_markup(true);
            state.bind(&badge, text, plain);
            badge.set_halign(gtk::Align::Start);
            badge.upcast()
        }
        Component::Image { src, alt, caption } => image(src, alt, caption, &host.theme, state).upcast(),
        Component::Ref { path: file, modified, snapshot, .. } => {
            let place = column(0);
            place.append(&build(snapshot, path, message));
            if let Some(live) = &host.live {
                let show = glib::clone!(#[weak] place, #[strong] message, #[to_owned] path, move |component: &Component| {
                    message.refresh(&path, component);
                    while let Some(old) = place.first_child() {
                        place.remove(&old);
                    }
                    place.append(&build(component, &path, &message));
                });
                live::follow(&place, live.clone(), path.to_vec(), file.clone(), *modified, show);
            }
            place.upcast()
        }
        Component::Skeleton => {
            let skeleton = gtk::Box::builder().accessible_role(gtk::AccessibleRole::Img).height_request(host.theme.skeleton_height)
                .hexpand(true).css_classes(["ui-skeleton"]).build();
            skeleton.update_property(&[gtk::accessible::Property::Label("Loading")]);
            skeleton.upcast()
        }
    }
}

/// Where an image's src points.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    File(PathBuf),
    Url(String),
}

fn source(src: &str) -> Source {
    let src = src.trim();
    if src.starts_with("http://") || src.starts_with("https://") {
        return Source::Url(src.to_string());
    }
    match src.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => Source::File(gtk::glib::home_dir().join(rest.trim_start_matches('/'))),
        _ => Source::File(PathBuf::from(src)),
    }
}

/// The picture at [src], as wide as it's given and no taller than [theme]'s images, in an outline;
/// a URL's loads in the background. Clicked, it opens in the viewer or browser. If it can't be loaded,
/// [alt] (or why not) shows in its place.
fn image(src: &str, alt: &str, caption: &str, theme: &Theme, state: &State) -> gtk::Box {
    let space = &theme.spacing;
    let column = column(space.xs);
    // Not a Scrollable, and never scrolled: the window only caps the picture's height, which it then fits.
    let frame = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::External)
        .propagate_natural_height(true).max_content_height(theme.image_tallest).hexpand(true).css_classes(["ui-image"]).build();
    column.append(&frame);
    if !caption.is_empty() {
        column.append(&bound(caption, "ui-caption", plain, state));
    }
    let source = source(src);
    let (frame_, alt_, shown) = (frame.clone(), alt.to_string(), source.clone());
    let show = move |texture: Result<gtk::gdk::Texture, String>| {
        let widget: gtk::Widget = match texture {
            Ok(texture) => picture(&texture, &alt_, shown.clone()).upcast(),
            Err(e) => {
                log::warn!("an image didn't load: {e}");
                let text = if alt_.is_empty() { "The image couldn't be loaded" } else { &alt_ };
                gtk::Label::builder().label(text).wrap(true).wrap_mode(pango::WrapMode::WordChar).max_width_chars(WRAPS)
                    .xalign(0.0).css_classes(["ui-image-missing"]).build().upcast()
            }
        };
        frame_.set_child(Some(&widget));
    };
    match source {
        Source::File(path) => show(gtk::gdk::Texture::from_filename(&path).map_err(|e| format!("{}: {e}", path.display()))),
        Source::Url(url) => {
            frame.set_child(Some(&gtk::Spinner::builder().spinning(true).halign(gtk::Align::Center)
                .margin_top(space.l).margin_bottom(space.l).build()));
            gtk::glib::spawn_future_local(async move { show(download(&url).await) });
        }
    }
    column
}

async fn download(url: &str) -> Result<gtk::gdk::Texture, String> {
    let curl = gtk::gio::Subprocess::newv(&["curl".as_ref(), "-fsSL".as_ref(), "--max-time".as_ref(), DOWNLOAD_SECONDS.as_ref(), "--".as_ref(), url.as_ref()],
        gtk::gio::SubprocessFlags::STDOUT_PIPE | gtk::gio::SubprocessFlags::STDERR_SILENCE).map_err(|e| e.to_string())?;
    let (out, _) = curl.communicate_future(None).await.map_err(|e| e.to_string())?;
    if !curl.is_successful() {
        return Err(format!("{url}: curl exited {}", curl.exit_status()));
    }
    let out = out.ok_or("no output")?;
    gtk::gdk::Texture::from_bytes(&out).map_err(|e| format!("{url}: {e}"))
}

fn picture(texture: &gtk::gdk::Texture, alt: &str, source: Source) -> gtk::Picture {
    let picture = gtk::Picture::builder().paintable(texture).content_fit(gtk::ContentFit::Contain).can_shrink(true)
        .cursor(&gtk::gdk::Cursor::from_name("pointer", None).expect("a pointer cursor")).build();
    if !alt.is_empty() {
        picture.set_alternative_text(Some(alt));
        picture.update_property(&[gtk::accessible::Property::Label(alt)]);
        tooltip::set(&picture, alt);
    }
    let click = gtk::GestureClick::new();
    // xdg-open rather than GTK's launchers, which need a session bus and its portal to open anything.
    click.connect_released(move |_, _, _, _| {
        let target: &std::ffi::OsStr = match &source {
            Source::File(path) => path.as_os_str(),
            Source::Url(url) => url.as_ref(),
        };
        if let Err(e) = gtk::gio::Subprocess::newv(&["xdg-open".as_ref(), target], gtk::gio::SubprocessFlags::NONE) {
            log::warn!("couldn't open an image: {e}");
        }
    });
    picture.add_controller(click);
    picture
}

/// [options] to pick one of (or any of, if [multiple]) under the question [text], and a button that
/// submits them; once [chosen], they show what was, the rest dimmed, and can't be picked again. What's
/// picked is their value, by [id].
fn choices(id: Option<&str>, text: &str, multiple: bool, options: &[String], chosen: &[String], path: &[usize], message: &Rc<Message>) -> gtk::Box {
    let column = column(message.host.theme.spacing.xs);
    column.add_css_class("ui-choices");
    if !text.is_empty() {
        column.append(&text_label(text, "ui-text"));
    }
    let answered = !chosen.is_empty();
    let buttons: Vec<gtk::CheckButton> = options.iter().map(|option| {
        // Its label wraps to the width it's given, as the chat's text does.
        let label = gtk::Label::builder().label(option).xalign(0.0).hexpand(true).wrap(true)
            .wrap_mode(pango::WrapMode::WordChar).max_width_chars(WRAPS).build();
        let button = gtk::CheckButton::builder().child(&label).active(chosen.contains(option)).sensitive(!answered).build();
        if answered && !chosen.contains(option) {
            button.add_css_class("dimmed");
        }
        button
    }).collect();
    if !multiple {
        for button in &buttons[1..] {
            button.set_group(Some(&buttons[0]));
        }
    }
    for button in &buttons {
        column.append(button);
    }
    let submit = gtk::Button::builder().label("Submit").css_classes(["primary"]).halign(gtk::Align::Start).sensitive(false).visible(!answered).build();
    let choices: Vec<_> = buttons.iter().map(|b| b.downgrade()).zip(options.iter().cloned()).collect();
    let picked = Rc::new(move || -> Vec<String> {
        choices.iter().filter(|(b, _)| b.upgrade().is_some_and(|b| b.is_active())).map(|(_, option)| option.clone()).collect()
    });
    for button in &buttons {
        button.connect_toggled(glib::clone!(#[weak] submit, #[strong] picked, #[strong] message, #[strong(rename_to = id)] id.map(String::from), move |_| {
            let picked = picked();
            submit.set_sensitive(!picked.is_empty());
            message.set(id.as_deref(), choice(multiple, &picked));
        }));
    }
    let (path, message) = (path.to_vec(), message.clone());
    submit.connect_clicked(move |submit| {
        let picked = picked();
        for button in &buttons {
            button.set_sensitive(false);
            if !button.is_active() {
                button.add_css_class("dimmed");
            }
        }
        submit.set_visible(false);
        (message.host.choose)(&path, &picked);
    });
    column.append(&submit);
    column
}

/// The box that ticks [check], at [path], done, and dims [what] (the check, or its card) while it is. Its
/// value goes by [id].
fn done_box(check: &Check, id: Option<&str>, what: &gtk::Box, path: &[usize], message: &Rc<Message>) -> gtk::CheckButton {
    let button = gtk::CheckButton::builder().active(check.done).valign(gtk::Align::Start).css_classes(["ui-done"]).build();
    tooltip::set(&button, "Done");
    if check.done {
        what.add_css_class("done");
    }
    let (id, path, message) = (id.map(String::from), path.to_vec(), message.clone());
    button.connect_toggled(glib::clone!(#[weak] what, move |button| {
        if button.is_active() { what.add_css_class("done") } else { what.remove_css_class("done") }
        message.tick(&path, button.is_active());
        message.set(id.as_deref(), button.is_active().into());
        (message.host.done)(&path, button.is_active());
        message.act(&path);
    }));
    button
}

fn column(spacing: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).build()
}

/// Names on the left, their values (markdown) on the right.
fn fields(fields: &BTreeMap<String, String>, space: &Spacing) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(space.m).row_spacing(space.xxs).css_classes(["ui-fields"]).build();
    for (y, (name, value)) in fields.iter().enumerate() {
        let name = gtk::Label::builder().label(name).css_classes(["ui-name"]).xalign(0.0).valign(gtk::Align::Start).build();
        grid.attach(&name, 0, y as i32, 1, 1);
        grid.attach(&text_label(value, "ui-value"), 1, y as i32, 1, 1);
    }
    grid
}

fn badge(text: &str, tone: &Tone) -> gtk::Label {
    gtk::Label::builder().label(text).css_classes(["ui-badge", tone_class(tone)]).build()
}

fn tone_class(tone: &Tone) -> &'static str {
    match tone {
        Tone::Neutral => "neutral",
        Tone::Good => "good",
        Tone::Warn => "warn",
        Tone::Bad => "bad",
    }
}

/// [text] in a label, as [markup] makes it with what it refers to in [state].
fn bound(text: &str, class: &str, markup: impl Fn(&str, &State) -> String + 'static, state: &State) -> gtk::Label {
    let label = label("", class);
    state.bind(&label, text, markup);
    label
}

/// Markdown [text] as markup.
fn rich(text: &str, state: &State) -> String {
    markdown::to_pango_with(text, |text| state.fill(text))
}

/// [text] as it is, as markup.
fn plain(text: &str, state: &State) -> String {
    glib_escape(&state.fill(text))
}

/// [markdown] in a label.
fn text_label(markdown: &str, class: &str) -> gtk::Label {
    label(&markdown::to_pango(markdown), class)
}

/// A label of Pango [markup] that wraps to its width.
fn label(markup: &str, class: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(markup)
        .use_markup(true)
        .css_classes([class])
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(WRAPS)
        .selectable(true)
        .build()
}

fn glib_escape(text: &str) -> String {
    gtk::glib::markup_escape_text(text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_escaped() {
        assert_eq!(glib_escape("A & B <c>"), "A &amp; B &lt;c&gt;");
    }

    #[test]
    fn an_image_comes_from_a_file_or_a_url() {
        let home = gtk::glib::home_dir();
        assert_eq!(source("https://x.org/a.png"), Source::Url("https://x.org/a.png".into()));
        assert_eq!(source(" http://x.org/a.png"), Source::Url("http://x.org/a.png".into()));
        assert_eq!(source("~/Pictures/a.png"), Source::File(home.join("Pictures/a.png")));
        assert_eq!(source("/tmp/a.png"), Source::File("/tmp/a.png".into()));
        assert_eq!(source("~bob/a.png"), Source::File("~bob/a.png".into()));
    }
}
