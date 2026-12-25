//! The standard components of a reply (see agent::reply) as widgets in the chat. Text in them is
//! markdown, drawn as the chat draws replies. Labels wrap to the width they're given rather than ask for
//! their text's, so a reply never widens the panel.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{glib, pango};
use gtk::prelude::*;

use crate::agent::reply::{Check, Component, Direction, Item, Tone};
use crate::ui::{markdown, theme, tooltip};

/// A check was ticked: its path in the reply (see reply::set_done) and whether it's done now.
pub type OnDone = Box<dyn Fn(&[usize], bool)>;
/// Choices were submitted: their path in the reply and the options chosen.
pub type OnChoose = Box<dyn Fn(&[usize], &[String])>;

/// A label's widest, in characters: so it's as wide as it's given, wrapping, rather than as its text.
const WRAPS: i32 = 1;
/// The longest an image's URL may take to download before it's shown as not loaded.
const DOWNLOAD_SECONDS: &str = "30";

/// A live ref is drawn in the box.
pub type OnLive = Box<dyn Fn(&gtk::Box, Live)>;

/// What a reply's components do when they're used.
pub struct Actions {
    pub done: OnDone,
    pub choose: OnChoose,
    pub live: OnLive,
}

/// A live ref, to follow while it's drawn (see reply::Component::Ref).
pub struct Live {
    /// Where it is in its reply.
    pub path: Vec<usize>,
    pub file: String,
    pub modified: u64,
    /// Draws what its file holds now in place of what it did.
    pub show: Box<dyn Fn(&Component)>,
}

/// [component] as a widget, as wide as the chat.
pub fn widget(component: &Component, actions: &Rc<Actions>) -> gtk::Widget {
    let root = build(component, &[], actions);
    root.add_css_class("ui");
    root.set_halign(gtk::Align::Fill);
    root.set_hexpand(true);
    root
}

/// [component], at [path] in its reply.
fn build(component: &Component, path: &[usize], actions: &Rc<Actions>) -> gtk::Widget {
    let child = |i: usize, c: &Component| build(c, &[path, &[i]].concat(), actions);
    match component {
        Component::Text { text } => text_label(text, "ui-text").upcast(),
        Component::Check(check) => {
            let row = gtk::Box::builder().spacing(theme::SPACE_S).css_classes(["ui-check"]).build();
            row.append(&done_box(check, &row, path, actions));
            if !check.text.is_empty() {
                let text = text_label(&check.text, "ui-text");
                text.set_hexpand(true);
                row.append(&text);
            }
            row.upcast()
        }
        Component::Card { title, check, subtitle, link, fields: f, tags, body, children, .. } => {
            let card = column(theme::SPACE_XS);
            card.add_css_class("ui-card");
            let heading = if link.is_empty() {
                glib_escape(title)
            } else {
                format!("<a href=\"{}\">{}</a>", glib_escape(link), glib_escape(title))
            };
            let top = gtk::Box::builder().spacing(theme::SPACE_S).build();
            top.append(&label(&heading, "ui-title"));
            if let Some(check) = check {
                top.append(&done_box(check, &card, path, actions));
            }
            card.append(&top);
            if !subtitle.is_empty() {
                card.append(&label(&glib_escape(subtitle), "ui-subtitle"));
            }
            if !tags.is_empty() {
                let row = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(theme::SPACE_XS as u32)
                    .row_spacing(theme::SPACE_XS as u32).max_children_per_line(8).build();
                for tag in tags {
                    row.append(&badge(tag, &Tone::Neutral));
                }
                card.append(&row);
            }
            if !f.is_empty() {
                card.append(&fields(f));
            }
            if !body.is_empty() {
                card.append(&text_label(body, "ui-text"));
            }
            for (i, c) in children.iter().enumerate() {
                card.append(&child(i, c));
            }
            card.upcast()
        }
        Component::Grid { columns, children } => {
            let grid = gtk::Grid::builder().column_homogeneous(true).column_spacing(theme::SPACE_S).row_spacing(theme::SPACE_S).hexpand(true).build();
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
                .spacing(theme::SPACE_S).homogeneous(horizontal).build();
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
            let list = column(theme::SPACE_XS);
            for (i, item) in items.iter().enumerate() {
                let row = gtk::Box::builder().spacing(theme::SPACE_S).build();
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
        Component::Fields { fields: f } => fields(f).upcast(),
        Component::Choices { text, multiple, options, chosen } => choices(text, *multiple, options, chosen, path, actions).upcast(),
        Component::Badge { text, tone } => {
            let badge = badge(text, tone);
            badge.set_halign(gtk::Align::Start);
            badge.upcast()
        }
        Component::Image { src, alt, caption } => image(src, alt, caption).upcast(),
        Component::Ref { path: file, modified, snapshot, .. } => {
            let place = column(0);
            place.append(&build(snapshot, path, actions));
            let show = glib::clone!(#[weak] place, #[strong] actions, #[to_owned] path, move |component: &Component| {
                while let Some(old) = place.first_child() {
                    place.remove(&old);
                }
                place.append(&build(component, &path, &actions));
            });
            (actions.live)(&place, Live { path: path.to_vec(), file: file.clone(), modified: *modified, show: Box::new(show) });
            place.upcast()
        }
        Component::Skeleton => {
            let skeleton = gtk::Box::builder().accessible_role(gtk::AccessibleRole::Img).height_request(theme::SKELETON_HEIGHT)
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

/// The picture at [src], as wide as it's given and no taller than theme::IMAGE_TALLEST, in an outline;
/// a URL's loads in the background. Clicked, it opens in the viewer or browser. If it can't be loaded,
/// [alt] (or why not) shows in its place.
fn image(src: &str, alt: &str, caption: &str) -> gtk::Box {
    let column = column(theme::SPACE_XS);
    // Not a Scrollable, and never scrolled: the window only caps the picture's height, which it then fits.
    let frame = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::External)
        .propagate_natural_height(true).max_content_height(theme::IMAGE_TALLEST).hexpand(true).css_classes(["ui-image"]).build();
    column.append(&frame);
    if !caption.is_empty() {
        column.append(&label(&glib_escape(caption), "ui-caption"));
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
                .margin_top(theme::SPACE_L).margin_bottom(theme::SPACE_L).build()));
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
/// submits them; once [chosen], they show what was, the rest dimmed, and can't be picked again.
fn choices(text: &str, multiple: bool, options: &[String], chosen: &[String], path: &[usize], actions: &Rc<Actions>) -> gtk::Box {
    let column = column(theme::SPACE_XS);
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
    for button in &buttons {
        let choices: Vec<_> = buttons.iter().map(|b| b.downgrade()).collect();
        button.connect_toggled(glib::clone!(#[weak] submit, move |_| {
            submit.set_sensitive(choices.iter().filter_map(|b| b.upgrade()).any(|b| b.is_active()));
        }));
    }
    let (options, path, actions) = (options.to_vec(), path.to_vec(), actions.clone());
    submit.connect_clicked(move |submit| {
        let picked: Vec<String> = buttons.iter().zip(&options).filter(|(b, _)| b.is_active()).map(|(_, o)| o.clone()).collect();
        for button in &buttons {
            button.set_sensitive(false);
            if !button.is_active() {
                button.add_css_class("dimmed");
            }
        }
        submit.set_visible(false);
        (actions.choose)(&path, &picked);
    });
    column.append(&submit);
    column
}

/// The box that ticks [check], at [path], done, and dims [what] (the check, or its card) while it is.
fn done_box(check: &Check, what: &gtk::Box, path: &[usize], actions: &Rc<Actions>) -> gtk::CheckButton {
    let button = gtk::CheckButton::builder().active(check.done).valign(gtk::Align::Start).css_classes(["ui-done"]).build();
    tooltip::set(&button, "Done");
    if check.done {
        what.add_css_class("done");
    }
    let (path, actions) = (path.to_vec(), actions.clone());
    button.connect_toggled(glib::clone!(#[weak] what, move |button| {
        if button.is_active() { what.add_css_class("done") } else { what.remove_css_class("done") }
        (actions.done)(&path, button.is_active());
    }));
    button
}

fn column(spacing: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).build()
}

/// Names on the left, their values (markdown) on the right.
fn fields(fields: &BTreeMap<String, String>) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(theme::SPACE_M).row_spacing(theme::SPACE_XXS).css_classes(["ui-fields"]).build();
    for (y, (name, value)) in fields.iter().enumerate() {
        let name = gtk::Label::builder().label(name).css_classes(["ui-name"]).xalign(0.0).valign(gtk::Align::Start).build();
        grid.attach(&name, 0, y as i32, 1, 1);
        grid.attach(&text_label(value, "ui-value"), 1, y as i32, 1, 1);
    }
    grid
}

fn badge(text: &str, tone: &Tone) -> gtk::Label {
    let tone = match tone {
        Tone::Neutral => "neutral",
        Tone::Good => "good",
        Tone::Warn => "warn",
        Tone::Bad => "bad",
    };
    gtk::Label::builder().label(text).css_classes(["ui-badge", tone]).build()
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
