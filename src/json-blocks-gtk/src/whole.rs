//! The widgets of the components drawn again whole when they change, and the labels of all of them. Labels
//! wrap to the width they're given rather than ask for their text's, so a component never widens the view
//! it's in.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{glib, pango};
use gtk::prelude::*;
use json_blocks::{State, Theme, choice};
use json_blocks::theme::Spacing;

use crate::node::{Place, Words};
use crate::{markdown, tooltip};

/// A label's widest, in characters: so it's as wide as it's given, wrapping, rather than as its text.
pub const WRAPS: i32 = 1;
/// The longest an image's URL may take to download before it's shown as not loaded.
const DOWNLOAD_SECONDS: &str = "30";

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
pub fn image(src: &str, alt: &str, caption: &str, theme: &Theme, state: &State) -> gtk::Box {
    let space = &theme.spacing;
    let column = column(space.xs);
    // Not a Scrollable, and never scrolled: the window only caps the picture's height, which it then fits.
    let frame = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::External)
        .propagate_natural_height(true).max_content_height(theme.image_tallest).hexpand(true).css_classes(["ui-image"]).build();
    column.append(&frame);
    if !caption.is_empty() {
        let words = Words::new("ui-caption");
        words.show(caption, plain, state);
        column.append(&words.label);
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
/// picked is their value, by [id]; drawn again, they show it.
pub fn choices(id: Option<&str>, text: &str, multiple: bool, options: &[String], chosen: &[String], place: &Rc<Place>) -> gtk::Box {
    let message = place.message();
    let column = column(message.host.theme.spacing.xs);
    column.add_css_class("ui-choices");
    if !text.is_empty() {
        column.append(&text_label(text, "ui-text"));
    }
    let answered = !chosen.is_empty();
    let picked = if answered { chosen.to_vec() } else { id.map(|id| message.state.picked(id)).unwrap_or_default() };
    let buttons: Vec<gtk::CheckButton> = options.iter().map(|option| {
        // Its label wraps to the width it's given, as the chat's text does.
        let label = gtk::Label::builder().label(option).xalign(0.0).hexpand(true).wrap(true)
            .wrap_mode(pango::WrapMode::WordChar).max_width_chars(WRAPS).build();
        let button = gtk::CheckButton::builder().child(&label).active(picked.contains(option)).sensitive(!answered).build();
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
    let submit = gtk::Button::builder().label("Submit").css_classes(["primary"]).halign(gtk::Align::Start).sensitive(!picked.is_empty()).visible(!answered).build();
    let choices: Vec<_> = buttons.iter().map(|b| b.downgrade()).zip(options.iter().cloned()).collect();
    let picked = Rc::new(move || -> Vec<String> {
        choices.iter().filter(|(b, _)| b.upgrade().is_some_and(|b| b.is_active())).map(|(_, option)| option.clone()).collect()
    });
    for button in &buttons {
        button.connect_toggled(glib::clone!(#[weak] submit, #[strong] picked, #[strong] place, move |_| {
            let picked = picked();
            submit.set_sensitive(!picked.is_empty());
            place.hold(choice(multiple, &picked), false);
        }));
    }
    submit.connect_clicked(glib::clone!(#[strong] place, move |submit| {
        let picked = picked();
        for button in &buttons {
            button.set_sensitive(false);
            if !button.is_active() {
                button.add_css_class("dimmed");
            }
        }
        submit.set_visible(false);
        let (message, path) = (place.message(), place.path());
        let Some(answer) = message.state.choose(&path, &picked) else { return };
        (message.host.choose)(&path, &picked, &answer);
        message.changed(false);
    }));
    column.append(&submit);
    column
}

/// Options to pick one of, still to be given, as wide as the one picked, which is cut short if there's no room.
pub fn select() -> gtk::DropDown {
    let factory = |ellipsize: pango::EllipsizeMode| {
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let label = gtk::Label::builder().xalign(0.0).ellipsize(ellipsize).build();
            item.downcast_ref::<gtk::ListItem>().expect("a list item").set_child(Some(&label));
        });
        factory.connect_bind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
            let option = item.item().and_downcast::<gtk::StringObject>().expect("an option");
            item.child().and_downcast::<gtk::Label>().expect("its label").set_label(&option.string());
        });
        factory
    };
    gtk::DropDown::builder().factory(&factory(pango::EllipsizeMode::End)).list_factory(&factory(pango::EllipsizeMode::None))
        .halign(gtk::Align::Start).valign(gtk::Align::Center).css_classes(["ui-select"]).build()
}

/// The option [select] has picked, blank if it has none.
pub fn option(select: &gtk::DropDown) -> String {
    select.selected_item().and_downcast::<gtk::StringObject>().map(|option| option.string().into()).unwrap_or_default()
}

/// [rows] of cells (markdown) under the [columns]' headings.
pub fn table(columns: &[String], rows: &[Vec<String>]) -> gtk::Grid {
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
    table
}

/// A row of [tags], wrapping.
pub fn tags(tags: &[String], space: &Spacing) -> gtk::FlowBox {
    let row = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(space.xs as u32)
        .row_spacing(space.xs as u32).max_children_per_line(8).build();
    for tag in tags {
        row.append(&gtk::Label::builder().label(tag).css_classes(["ui-badge", "neutral"]).build());
    }
    row
}

pub fn column(spacing: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).build()
}

/// Names on the left, their values (markdown) on the right.
pub fn fields(fields: &BTreeMap<String, String>, space: &Spacing) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(space.m).row_spacing(space.xxs).css_classes(["ui-fields"]).build();
    for (y, (name, value)) in fields.iter().enumerate() {
        let name = gtk::Label::builder().label(name).css_classes(["ui-name"]).xalign(0.0).valign(gtk::Align::Start).build();
        grid.attach(&name, 0, y as i32, 1, 1);
        grid.attach(&text_label(value, "ui-value"), 1, y as i32, 1, 1);
    }
    grid
}

/// The place of a component still to come.
pub fn skeleton(height: i32) -> gtk::Box {
    let skeleton = gtk::Box::builder().accessible_role(gtk::AccessibleRole::Img).height_request(height)
        .hexpand(true).css_classes(["ui-skeleton"]).build();
    skeleton.update_property(&[gtk::accessible::Property::Label("Loading")]);
    skeleton
}

/// Markdown [text] as markup.
pub fn rich(text: &str, state: &State) -> String {
    markdown::to_pango_with(text, |text| state.fill(text))
}

/// [text] as it is, as markup.
pub fn plain(text: &str, state: &State) -> String {
    glib_escape(&state.fill(text))
}

/// [markdown] in a label.
fn text_label(markdown: &str, class: &str) -> gtk::Label {
    label(&markdown::to_pango(markdown), class)
}

/// A label of Pango [markup] that wraps to its width.
pub fn label(markup: &str, class: &str) -> gtk::Label {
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

pub fn glib_escape(text: &str) -> String {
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
