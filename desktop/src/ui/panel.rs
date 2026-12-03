//! The chat panel's card: the conversations on the left (unless put away), and beside them what Saambha
//! is doing, the current conversation, a box to type a command in with how much of the model's context
//! it fills and the model under it, and what else can be done about it.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::server::history::{Conversation, Entry};
use crate::server::status::{Activity, State, Step};
use crate::ui::chat::{self, Row};
use crate::ui::icon;
use crate::ui::saved::Saved;
use crate::ui::server::Server;
use crate::ui::theme;

const BUBBLE_CHARS: i32 = 40; // a bubble's widest, roughly

pub struct Panel {
    server: Server,
    card: gtk::Box,
    sidebar: gtk::Box,
    conversations: gtk::ListBox,
    list_button: gtk::Button,
    /// Whether the conversations are listed, kept for next time.
    listing: Saved<bool>,
    resized: Box<dyn Fn()>,
    title: gtk::Label,
    line: gtk::Label,
    pairing: gtk::Box,
    asking: gtk::Label,
    stop: gtk::Button,
    chat: gtk::Box,
    /// The steps of the command being worked on, at the end of the chat.
    working: gtk::Box,
    working_on: RefCell<Vec<Step>>,
    scroller: gtk::ScrolledWindow,
    text: gtk::Entry,
    context: gtk::Label,
    model: gtk::Button,
    model_name: gtk::Label,
    model_arrow: gtk::Label,
    models: gtk::Box,
    models_popup: gtk::Popover,
    /// The conversations listed, in order: their session, title and last time.
    listed: RefCell<Vec<(String, String, f64)>>,
    shown: RefCell<Option<Vec<Entry>>>,
}

impl Panel {
    /// The card, listing the conversations as kept in [listing]; [close] puts it away, [logs] opens the
    /// detailed logs, and [resized] is told when its size changes.
    pub fn new(server: Server, listing: Saved<bool>, close: impl Fn() + 'static, logs: impl Fn() + 'static,
               resized: impl Fn() + 'static) -> Rc<Self> {
        let conversations = gtk::ListBox::builder().css_classes(["conversations"]).build();
        conversations.set_placeholder(Some(&gtk::Label::builder().label("No conversations yet").css_classes(["empty"]).margin_top(theme::SPACE_L).build()));
        let sidebar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sidebar"]).width_request(theme::SIDEBAR_WIDTH)
            .visible(listing.load().unwrap_or(true)).build();
        sidebar.append(&bar(&[gtk::Label::builder().label("Conversations").css_classes(["sidebar-title"]).build().upcast()]));
        sidebar.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&conversations).build());

        let title = fitted(gtk::Label::builder().css_classes(["title"]).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        let list_button = icon_button(icon::CONVERSATIONS, "");
        let logs_button = icon_button(icon::LOGS, "Detailed logs");
        let new_button = icon_button(icon::NEW, "New conversation");
        let close_button = icon_button(icon::CLOSE, "Close");
        let header = bar(&[list_button.clone().upcast(), title.clone().upcast(),
                           logs_button.clone().upcast(), new_button.clone().upcast(), close_button.clone().upcast()]);

        let asking = fitted(gtk::Label::builder().hexpand(true).xalign(0.0).wrap(true).build());
        let deny = gtk::Button::with_label("Deny");
        let allow = gtk::Button::builder().label("Allow").css_classes(["primary"]).build();
        let pairing = gtk::Box::builder().css_classes(["pairing"]).spacing(theme::GAP).visible(false).build();
        pairing.append(&asking);
        pairing.append(&deny);
        pairing.append(&allow);

        let chat = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["chat"]).spacing(theme::SPACE_S).build();
        let working = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        chat.append(&working);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&chat)
            .build();

        let stop = gtk::Button::builder().label("Stop speaking").halign(gtk::Align::Center).visible(false).build();
        let text = gtk::Entry::builder().placeholder_text("Type a command").hexpand(true).build();
        let send_button = icon_button(icon::SEND, "Send");
        send_button.add_css_class("primary");
        let compose = gtk::Box::builder().spacing(theme::GAP).build();
        compose.append(&text);
        compose.append(&send_button);
        let models = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let context = gtk::Label::builder().css_classes(["meta"]).visible(false).build();
        // Offering nothing to switch to until the models are listed (see show_models).
        let (model_name, model_arrow) = (gtk::Label::new(None), gtk::Label::builder().label("▾").visible(false).build());
        let model_parts = gtk::Box::builder().spacing(theme::SPACE_XS).build();
        model_parts.append(&model_name);
        model_parts.append(&model_arrow);
        let model = gtk::Button::builder().child(&model_parts).css_classes(["meta", "model"]).tooltip_text("Model").sensitive(false).build();
        // Over the panel, above the model and lined up with its right edge (the panel's content edge),
        // so choosing one changes nothing in the panel's layout and nothing sticks out of it.
        let models_popup = gtk::Popover::builder().child(&models).css_classes(["models"]).position(gtk::PositionType::Top)
            .halign(gtk::Align::End).has_arrow(false).build();
        models_popup.set_parent(&model);
        let line = fitted(gtk::Label::builder().css_classes(["meta"]).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        let meta = gtk::Box::builder().spacing(theme::SPACE_L).build();
        meta.append(&line);
        meta.append(&context);
        meta.append(&model);
        let footer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["footer"]).spacing(theme::SPACE_S).build();
        for part in [stop.upcast_ref::<gtk::Widget>(), compose.upcast_ref(), meta.upcast_ref()] {
            footer.append(part);
        }

        let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        for part in [header.upcast_ref::<gtk::Widget>(), pairing.upcast_ref(), scroller.upcast_ref(), footer.upcast_ref()] {
            main.append(part);
        }
        let card = gtk::Box::builder().css_classes(["card"]).overflow(gtk::Overflow::Hidden).build();
        card.append(&sidebar);
        card.append(&main);

        let panel = Rc::new(Panel {
            server, card, sidebar, conversations, list_button, listing, resized: Box::new(resized), title, line, pairing, asking, stop, chat, working, working_on: RefCell::new(Vec::new()), scroller, text, context, model, model_name,
            model_arrow, models, models_popup, listed: RefCell::new(Vec::new()), shown: RefCell::new(None),
        });
        panel.show_listing();
        panel.list_button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            let listed = !panel.sidebar.get_visible();
            panel.sidebar.set_visible(listed);
            panel.listing.save(&listed);
            panel.show_listing();
            (panel.resized)();
        }));
        close_button.connect_clicked(move |_| close());
        logs_button.connect_clicked(move |_| logs());
        new_button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.server.new_conversation();
            panel.show(None);
            panel.focus();
        }));
        panel.conversations.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let session = panel.listed.borrow().get(row.index() as usize).map(|(session, ..)| session.clone());
            if let Some(session) = session {
                panel.server.resume(&session);
                panel.show(None);
                panel.focus();
            }
        }));
        for (button, allowed) in [(allow, true), (deny, false)] {
            let server = panel.server.clone();
            button.connect_clicked(move |_| server.answer_pairing(allowed));
        }
        panel.stop.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.server.stop_speaking()));
        panel.text.connect_activate(glib::clone!(#[weak] panel, move |_| panel.send()));
        send_button.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.send()));
        panel.model.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.models_popup.popup();
        }));
        panel
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.card
    }

    /// Sizes the card for a screen [height] pixels tall: the size it then is, border and all. The
    /// conversation's side takes what the sidebar leaves of it, so nothing inside makes it bigger.
    pub fn fit(&self, height: i32) -> (i32, i32) {
        let sidebar = if self.sidebar.get_visible() { theme::SIDEBAR_WIDTH } else { 0 };
        let size = (theme::CONVERSATION_WIDTH + sidebar, theme::PANEL_TALLEST.min(height - 2 * theme::SPACE_M));
        self.card.set_size_request(size.0, size.1);
        size
    }

    fn show_listing(&self) {
        let listed = self.sidebar.get_visible();
        self.list_button.set_tooltip_text(Some(if listed { "Hide conversations" } else { "Show conversations" }));
        if listed { self.list_button.add_css_class("on") } else { self.list_button.remove_css_class("on") }
    }

    /// Puts the keyboard in the box to type a command in, the latest of the chat in view, and the
    /// models to switch to up to date.
    pub fn focus(self: &Rc<Self>) {
        self.text.grab_focus();
        self.scroll_to_end();
        let panel = self.clone();
        glib::spawn_future_local(async move {
            let models = panel.server.models().await;
            panel.show_models(models);
        });
    }

    /// Shows [status] (else keeps what's shown), the conversations, the current one and its title, and
    /// how much of the model's context it leaves.
    pub fn show(&self, status: Option<&Activity>) {
        if let Some(status) = status {
            let (state, line) = status.look();
            self.line.set_label(if state == State::Ready { "" } else { &line });
            self.pairing.set_visible(status.pairing.is_some());
            self.asking.set_label(&status.pairing.as_ref().map(|p| format!("{p} wants to connect")).unwrap_or_default());
            self.stop.set_visible(status.speaking);
            self.show_working(&status.steps);
        }
        let conversations = self.server.conversations();
        let current = self.server.session();
        self.show_conversations(&conversations, current.as_deref());
        let conversation = current.and_then(|session| conversations.into_iter().find(|c| c.session == session));
        let title = conversation.as_ref().map(chat::title).filter(|title| !title.is_empty()).unwrap_or_else(|| "New conversation".into());
        self.title.set_label(&title);
        self.title.set_tooltip_text(Some(&title));
        self.show_chat(conversation.map(|c| c.entries).unwrap_or_default());
        let context = self.server.context();
        if let Some(context) = context {
            let (used, level) = chat::context(context);
            self.context.set_label(&used);
            self.context.set_css_classes(&["meta", "context", level]);
            self.context.set_tooltip_text(Some(&format!("Context: {} of {} tokens used", context.used, context.window)));
        }
        self.context.set_visible(context.is_some());
        self.model_name.set_label(&self.server.model());
    }

    /// Runs what's typed as a command, showing it at once; the reply comes with the history.
    fn send(self: &Rc<Self>) {
        let text = self.text.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.text.set_text("");
        if let Some(empty) = self.chat.first_child().filter(|c| c.has_css_class("empty")) {
            self.chat.remove(&empty);
        }
        let pending = bubble("said", &text);
        pending.add_css_class("pending");
        self.chat.insert_child_after(&pending, self.working.prev_sibling().as_ref());
        self.scroll_to_end();
        let panel = self.clone();
        glib::spawn_future_local(async move {
            panel.server.send_command(&text).await;
            panel.show(None);
        });
    }

    /// Lists [conversations], [current] (a session) selected.
    fn show_conversations(&self, conversations: &[Conversation], current: Option<&str>) {
        let listed: Vec<(String, String, f64)> = conversations.iter()
            .map(|c| (c.session.clone(), chat::title(c), c.entries.last().map_or(0.0, |e| e.time)))
            .collect();
        if *self.listed.borrow() != listed {
            self.conversations.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for (_, title, time) in &listed {
                let row = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).build();
                row.append(&fitted(gtk::Label::builder().label(title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build()));
                row.append(&gtk::Label::builder().label(chat::when(*time, &now)).css_classes(["when"]).xalign(0.0).build());
                self.conversations.append(&row);
            }
            *self.listed.borrow_mut() = listed;
        }
        let at = current.and_then(|current| self.listed.borrow().iter().position(|(session, ..)| session == current));
        match at.and_then(|at| self.conversations.row_at_index(at as i32)) {
            Some(row) => self.conversations.select_row(Some(&row)),
            None => self.conversations.unselect_all(),
        }
    }

    /// Lists [steps] as the agent takes them, under the command; none, and nothing's shown.
    fn show_working(&self, steps: &[Step]) {
        if *self.working_on.borrow() == steps {
            return;
        }
        clear(&self.working);
        for taken in steps {
            self.working.append(&step(&taken.what, taken.done));
        }
        self.working.set_visible(!steps.is_empty());
        *self.working_on.borrow_mut() = steps.to_vec();
        self.scroll_to_end();
    }

    fn show_chat(&self, entries: Vec<Entry>) {
        if self.shown.borrow().as_ref() == Some(&entries) {
            return;
        }
        let rows = chat::rows(&entries, &glib::DateTime::now_local().expect("the time now"));
        *self.shown.borrow_mut() = Some(entries);
        clear(&self.chat);
        if rows.is_empty() {
            let empty = gtk::Label::builder()
                .label("Your commands and Saambha's replies show up here")
                .css_classes(["empty"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .vexpand(true)
                .build();
            self.chat.append(&empty);
        }
        for row in rows {
            let widget: gtk::Widget = match row {
                Row::When(time) => gtk::Label::builder().label(time).css_classes(["when"]).build().upcast(),
                Row::Said(text) => bubble("said", &text).upcast(),
                Row::Steps(steps) => taken(&steps).upcast(),
                Row::Reply(text) => bubble("reply", &text).upcast(),
                Row::Details(text) => bubble("details", &text).upcast(),
            };
            self.chat.append(&widget);
        }
        self.chat.append(&self.working);
        self.scroll_to_end();
    }

    /// Offers [models] to switch to: none, and the model is only named.
    fn show_models(self: &Rc<Self>, models: Vec<String>) {
        let current = self.server.model();
        self.model_name.set_label(&current);
        self.model_arrow.set_visible(!models.is_empty());
        self.model.set_sensitive(!models.is_empty());
        clear(&self.models);
        for model in models {
            let choice = gtk::Button::builder().label(&model).css_classes(["choice"]).build();
            if model == current {
                choice.add_css_class("current");
            }
            choice.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| {
                panel.models_popup.popdown();
                let (panel, model) = (panel.clone(), model.clone());
                glib::spawn_future_local(async move {
                    panel.server.switch_model(&model).await;
                    panel.focus();
                });
            }));
            self.models.append(&choice);
        }
    }

    /// Scrolls to the end once the chat's laid out.
    fn scroll_to_end(&self) {
        let adjustment = self.scroller.vadjustment();
        glib::idle_add_local_once(move || adjustment.set_value(adjustment.upper() - adjustment.page_size()));
    }
}

/// A header: the sidebar's and the conversation's are one height, with [parts] on its centre line. They
/// come with their own room around them (theme::ICON_PAD), so none goes between.
fn bar(parts: &[gtk::Widget]) -> gtk::Box {
    let bar = gtk::Box::builder().css_classes(["bar"]).build();
    for part in parts {
        part.set_valign(gtk::Align::Center);
        bar.append(part);
    }
    bar
}

/// [label], which shortens or wraps its text, asking only for the width it's given rather than its
/// text's: otherwise a long line would widen the panel past the size its placement assumes.
fn fitted(label: gtk::Label) -> gtk::Label {
    label.set_max_width_chars(1);
    label
}

fn icon_button(strokes: icon::Strokes, tooltip: &str) -> gtk::Button {
    gtk::Button::builder().child(&icon::new(strokes)).css_classes(["icon"]).tooltip_text(tooltip).build()
}

/// A reply's [steps], folded into one line that opens to list them.
fn taken(steps: &[String]) -> gtk::Expander {
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).margin_top(theme::SPACE_S).build();
    for what in steps {
        list.append(&step(what, true));
    }
    let count = match steps.len() {
        1 => "1 step".to_string(),
        n => format!("{n} steps"),
    };
    gtk::Expander::builder().label(count).child(&list).css_classes(["steps"]).build()
}

/// A step: a check once it's done, a spinner while it runs. The marks share one width, so the steps'
/// text lines up.
fn step(what: &str, done: bool) -> gtk::Box {
    let mark: gtk::Widget = match done {
        true => gtk::DrawingArea::upcast(icon::new(icon::DONE)),
        false => gtk::Spinner::builder().spinning(true).build().upcast(),
    };
    if done {
        mark.add_css_class("done");
    }
    mark.set_hexpand(true);
    let slot = gtk::Box::builder().width_request(theme::ICON).valign(gtk::Align::Center).build();
    slot.append(&mark);
    let row = gtk::Box::builder().spacing(theme::GAP).build();
    row.append(&slot);
    row.append(&fitted(gtk::Label::builder().label(what).tooltip_text(what).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build()));
    row
}

fn bubble(kind: &str, text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes([kind])
        .halign(if kind == "said" { gtk::Align::End } else { gtk::Align::Start })
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(BUBBLE_CHARS)
        .build()
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
