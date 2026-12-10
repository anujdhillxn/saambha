//! The chat panel's card: the conversations on the left (unless put away), and beside them what Saambha
//! is doing, the current conversation, a box to type a command in with how much of the model's context
//! it fills and the harness and model under it, and what else can be done about it.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::history::{Conversation, Entry};
use crate::status::{Activity, Step};
use crate::ui::chat::{self, Row};
use crate::agent::Usage;
use crate::ui::icon;
use crate::ui::saved::Saved;
use crate::ui::server::Server;
use crate::ui::theme;

/// A task as listed: its name, session, last time, whether its timer is on, whether it's running, and its
/// description.
type TaskRow = (String, Option<String>, Option<f64>, Option<bool>, bool, String);

/// The task a conversation is: its name, and what it is, for the card atop the chat.
type TaskCard = (String, crate::tasks::About);

/// What the chat shows: the conversation's exchanges, and its task's card if it's a task's.
type Shown = (Vec<Entry>, Option<TaskCard>);

const BUBBLE_CHARS: i32 = 40;
const PLACEHOLDER: &str = "Type a command"; // a bubble's widest, roughly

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
    pairing: gtk::Box,
    asking: gtk::Label,
    stop: gtk::Button,
    /// Pauses the reply being spoken, and carries it on.
    pause: gtk::ToggleButton,
    chat: gtk::Box,
    /// The steps of the command being worked on, at the end of the chat.
    /// The command running in the conversation shown, until its reply is in the history.
    pending: gtk::Label,
    working: gtk::Box,
    working_on: RefCell<Vec<Step>>,
    /// What's going on, as last told: its steps show only in the conversation they're in.
    activity: RefCell<Activity>,
    scroller: gtk::ScrolledWindow,
    /// Opens a copy of the conversation: there for one that's said something and isn't a task's.
    branch: gtk::Button,
    /// Above the chat, not scrolled with it: what the task is, when the conversation is a task's.
    pinned: gtk::Box,
    /// Beside a task's name in the header: shows or hides its card.
    toggle: gtk::Button,
    /// The tasks whose card is folded away, kept across restarts.
    collapsed: Saved<std::collections::HashSet<String>>,
    /// What's typed: Enter sends it, Shift+Enter starts a new line.
    text: gtk::TextView,
    /// Shown in [text] while it's empty: the command the last reply offered (Tab takes it), else a hint.
    placeholder: gtk::Label,
    /// The command the last reply offered, if it did.
    next: RefCell<String>,
    /// Pictures pasted into the command, sent with it: their files, and their thumbnails above the entry.
    attached: RefCell<Vec<std::path::PathBuf>>,
    attachments: gtk::Box,
    /// How full the model's context is: clicked, it compacts the conversation.
    context: gtk::Button,
    /// What the bar draws: the share used, and its colour.
    fill: Rc<std::cell::Cell<(f64, theme::Rgba)>>,
    model: gtk::Button,
    model_name: gtk::Label,
    model_arrow: gtk::Label,
    models: gtk::Box,
    models_popup: gtk::Popover,
    /// The Tasks section, its list, the tasks listed (name, session, last time, timer on, running), and when
    /// each was last looked at (kept in [seen_file]), for the dot on those with something new.
    tasks_section: gtk::Box,
    tasks: gtk::ListBox,
    tasks_listed: RefCell<Vec<TaskRow>>,
    seen: RefCell<std::collections::HashMap<String, f64>>,
    seen_file: Saved<std::collections::HashMap<String, f64>>,
    /// The conversations listed, in order: their session, title and last time.
    listed: RefCell<Vec<(String, String, f64, bool)>>,
    shown: Rc<RefCell<Option<Shown>>>,
    /// A task opened that has no conversation yet (it hasn't run): its card shows over a new conversation.
    viewing: RefCell<Option<String>>,
}

impl Panel {
    /// The card, listing the conversations as kept in [listing]; [close] puts it away, [logs] opens the
    /// detailed logs, and [resized] is told when its size changes.
    pub fn new(server: Server, listing: Saved<bool>, close: impl Fn() + 'static, logs: impl Fn() + 'static,
               resized: impl Fn() + 'static) -> Rc<Self> {
        let seen_file = Saved::new(glib::user_data_dir().join("saambha/tasks_seen.json"));
        let conversations = gtk::ListBox::builder().css_classes(["conversations"]).build();
        conversations.set_placeholder(Some(&gtk::Label::builder().label("No conversations yet").css_classes(["empty"]).margin_top(theme::SPACE_L).build()));
        let sidebar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sidebar"]).width_request(theme::SIDEBAR_WIDTH)
            .hexpand(false) // its width, however its rows expand: opening it mustn't narrow the conversation
            .visible(listing.load().unwrap_or(true)).build();
        let tasks = gtk::ListBox::builder().css_classes(["conversations"]).build();
        let tasks_section = gtk::Box::builder().orientation(gtk::Orientation::Vertical).visible(false).build();
        tasks_section.append(&bar(&[gtk::Label::builder().label("Tasks").css_classes(["sidebar-title"]).build().upcast()]));
        tasks_section.append(&tasks);
        sidebar.append(&tasks_section);
        let new_button = icon_button(icon::NEW, "New conversation");
        sidebar.append(&bar(&[gtk::Label::builder().label("Conversations").css_classes(["sidebar-title"]).xalign(0.0).hexpand(true).build().upcast(),
                              new_button.clone().upcast()]));
        sidebar.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&conversations).build());

        let title = fitted(gtk::Label::builder().css_classes(["title"]).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        let list_button = icon_button(icon::CONVERSATIONS, "");
        let menu_button = icon_button(icon::MENU, "Menu");
        let branch = menu_item(icon::BRANCH, "Branch", "Carry on in a copy of this conversation");
        branch.set_visible(false);
        let logs_button = menu_item(icon::LOGS, "Detailed logs", "");
        let menu_items = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        menu_items.append(&branch);
        menu_items.append(&logs_button);
        // Below the button and lined up with its right edge, like the models' popup above the model.
        let menu = gtk::Popover::builder().child(&menu_items).css_classes(["menu"]).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End).has_arrow(false).build();
        menu.set_parent(&menu_button);
        menu_button.connect_clicked(glib::clone!(#[weak] menu, move |_| menu.popup()));
        let close_button = icon_button(icon::CLOSE, "Close");
        // As wide as its name, so the toggle sits right after it, ellipsized when there isn't room:
        // the box it's in takes what's left of the header.
        title.set_hexpand(false);
        title.set_max_width_chars(-1);
        let toggle = icon_button(icon::COLLAPSE, "Hide the task's details");
        toggle.set_visible(false);
        toggle.add_css_class("toggle");
        let named = gtk::Box::builder().hexpand(true).build();
        named.append(&title);
        named.append(&toggle);
        let header = bar(&[list_button.clone().upcast(), named.upcast(), menu_button.upcast(), close_button.clone().upcast()]);

        let asking = fitted(gtk::Label::builder().hexpand(true).xalign(0.0).wrap(true).build());
        let deny = gtk::Button::with_label("Deny");
        let allow = gtk::Button::builder().label("Allow").css_classes(["primary"]).build();
        let pairing = gtk::Box::builder().css_classes(["pairing"]).spacing(theme::GAP).visible(false).build();
        pairing.append(&asking);
        pairing.append(&deny);
        pairing.append(&allow);

        let chat = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["chat"]).spacing(theme::SPACE_S).build();
        let working = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        let pending = bubble("said", "");
        pending.add_css_class("pending");
        pending.set_visible(false);
        chat.append(&pending);
        chat.append(&working);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&chat)
            .build();

        let text = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).hexpand(true).build();
        // As wide as the field, whatever it says (an offered command can be long): cut short past that.
        let placeholder = gtk::Label::builder().label(PLACEHOLDER).css_classes(["placeholder"]).xalign(0.0)
            .halign(gtk::Align::Fill).valign(gtk::Align::Start).can_target(false)
            .ellipsize(pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).build();
        text.buffer().connect_changed(glib::clone!(#[weak] placeholder, move |buffer| placeholder.set_visible(buffer.char_count() == 0)));
        let field = gtk::Overlay::builder().child(&gtk::ScrolledWindow::builder()
            .child(&text).hscrollbar_policy(gtk::PolicyType::Never).build()).build();
        // One line high, whatever is typed: more lines scroll.
        let line_height = text.create_pango_layout(Some("Ag")).pixel_size().1;
        if let Some(scroller) = field.child().and_downcast::<gtk::ScrolledWindow>() {
            scroller.set_min_content_height(line_height);
            scroller.set_max_content_height(line_height);
        }
        field.add_overlay(&placeholder);
        let suggested = placeholder.clone();
        field.add_css_class("field");
        field.set_hexpand(true);
        let send_button = icon_button(icon::SEND, "Send");
        send_button.add_css_class("primary");
        let stop = icon_button(icon::STOP, "Stop");
        for button in [&send_button, &stop] {
            button.add_css_class("action");
        }
        stop.add_css_class("stop");
        stop.set_visible(false);
        let pause = gtk::ToggleButton::builder().child(&icon::new(icon::PAUSE)).css_classes(["icon", "action"]).tooltip_text("Pause the reply").visible(false).build();
        pause.connect_toggled(|pause| {
            let paused = pause.is_active();
            pause.set_child(Some(&icon::new(if paused { icon::PLAY } else { icon::PAUSE })));
            pause.set_tooltip_text(Some(if paused { "Carry on with the reply" } else { "Pause the reply" }));
        });
        let models = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let fill: Rc<std::cell::Cell<(f64, theme::Rgba)>> = Rc::new(std::cell::Cell::new((0.0, theme::READY)));
        let context = gtk::Button::builder().child(&context_bar(fill.clone(), server.auto_compact())).css_classes(["context"])
            .valign(gtk::Align::Center).visible(false).build();
        // Offering nothing to switch to until the models are listed (see show_choices).
        let (model_name, model_arrow) = (gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).max_width_chars(theme::MODEL_NAME_CHARS).build(), gtk::Label::builder().label("▾").visible(false).build());
        let model_parts = gtk::Box::builder().spacing(theme::SPACE_XS).build();
        model_parts.append(&model_name);
        model_parts.append(&model_arrow);
        let model = gtk::Button::builder().child(&model_parts).css_classes(["meta", "model"]).tooltip_text("Harness, model and effort").sensitive(false).build();
        // Over the panel, above the model and lined up with its right edge (the panel's content edge),
        // so choosing one changes nothing in the panel's layout and nothing sticks out of it.
        let models_popup = gtk::Popover::builder().child(&models).css_classes(["models"]).position(gtk::PositionType::Top)
            .halign(gtk::Align::End).has_arrow(false).build();
        models_popup.set_parent(&model);
        let meta = gtk::Box::builder().spacing(theme::SPACE_L).build();
        meta.append(&context);
        model.set_hexpand(true);
        model.set_halign(gtk::Align::End); // on the right, with or without the context bar
        meta.append(&model);
        let actions = gtk::Box::builder().spacing(theme::SPACE_XS).build();
        for button in [send_button.upcast_ref::<gtk::Widget>(), stop.upcast_ref(), pause.upcast_ref()] {
            actions.append(button);
        }
        meta.append(&actions);
        let footer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["footer"]).spacing(theme::SPACE_S).build();
        let attachments = gtk::Box::builder().spacing(theme::GAP).visible(false).build();
        for part in [attachments.upcast_ref::<gtk::Widget>(), field.upcast_ref(), meta.upcast_ref()] {
            footer.append(part);
        }

        let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        let pinned = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["pinned"]).visible(false).build();
        for part in [header.upcast_ref::<gtk::Widget>(), pairing.upcast_ref(), pinned.upcast_ref(), scroller.upcast_ref(), footer.upcast_ref()] {
            main.append(part);
        }
        let card = gtk::Box::builder().css_classes(["card"]).overflow(gtk::Overflow::Hidden).build();
        card.append(&sidebar);
        card.append(&main);

        let panel = Rc::new(Panel {
            server, card, sidebar, conversations, list_button, listing, resized: Box::new(resized), title, pairing, asking, stop, pause, chat, pending, working, working_on: RefCell::new(Vec::new()), activity: RefCell::default(), scroller, branch, pinned, placeholder: suggested, next: RefCell::default(), toggle: toggle.clone(), collapsed: Saved::new(glib::user_data_dir().join("saambha/tasks_collapsed.json")), text, attached: RefCell::new(Vec::new()), attachments, context, fill, model, model_name,
            model_arrow, models, models_popup, listed: RefCell::new(Vec::new()), shown: Rc::default(), viewing: RefCell::new(None),
            seen: RefCell::new(seen_file.load().unwrap_or_default()), seen_file, tasks_section, tasks, tasks_listed: RefCell::new(Vec::new()),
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
        logs_button.connect_clicked(glib::clone!(#[weak] menu, move |_| {
            menu.popdown();
            logs();
        }));
        panel.context.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.server.compact()));
        panel.toggle.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            let Some(name) = panel.shown.borrow().as_ref().and_then(|(_, about)| about.as_ref().map(|(name, _)| name.clone())) else { return };
            let mut collapsed = panel.collapsed.load().unwrap_or_default();
            if !collapsed.remove(&name) {
                collapsed.insert(name.clone());
            }
            panel.collapsed.save(&collapsed);
            panel.fold(&name);
        }));
        panel.branch.connect_clicked(glib::clone!(#[weak] panel, #[weak] menu, move |_| {
            menu.popdown();
            panel.server.branch();
            panel.show(None);
            panel.focus();
        }));
        new_button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.viewing.replace(None);
            panel.server.new_conversation();
            panel.show(None);
            panel.focus();
        }));
        panel.tasks.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let task = panel.tasks_listed.borrow().get(row.index() as usize).map(|(name, session, last, ..)| (name.clone(), session.clone(), *last));
            let Some((name, session, last)) = task else { return };
            match session {
                Some(session) => {
                    panel.seen.borrow_mut().insert(name, last.unwrap_or(0.0));
                    panel.seen_file.save(&panel.seen.borrow());
                    panel.tasks_listed.borrow_mut().clear(); // to draw it again, without its dot
                    panel.viewing.replace(None);
                    panel.server.resume(&session);
                }
                None => {
                    panel.server.new_conversation();
                    panel.viewing.replace(Some(name));
                }
            }
            panel.show(None);
            panel.focus();
        }));
        // Tasks run on their own: look for what they've said now and then.
        glib::timeout_add_seconds_local(10, glib::clone!(#[weak] panel, #[upgrade_or] glib::ControlFlow::Break, move || {
            if panel.card.is_mapped() {
                panel.show_tasks();
            }
            glib::ControlFlow::Continue
        }));
        panel.conversations.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let session = panel.listed.borrow().get(row.index() as usize).map(|(session, ..)| session.clone());
            if let Some(session) = session {
                panel.viewing.replace(None);
                panel.server.resume(&session);
                panel.show(None);
                panel.focus();
            }
        }));
        for (button, allowed) in [(allow, true), (deny, false)] {
            let server = panel.server.clone();
            button.connect_clicked(move |_| server.answer_pairing(allowed));
        }
        panel.stop.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.server.stop(panel.server.session().as_deref())));
        panel.pause.connect_toggled(glib::clone!(#[weak] panel, move |pause| panel.server.pause_speaking(pause.is_active())));
        // Ctrl+V with a picture on the clipboard attaches it; otherwise the entry pastes text as usual.
        let paste = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        paste.connect_key_pressed(glib::clone!(#[weak] panel, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, modifiers| {
            if matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter) && !modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                panel.send();
                return glib::Propagation::Stop;
            }
            // Tab in an empty field takes the command the last reply offered.
            if key == gtk::gdk::Key::Tab && panel.text.buffer().char_count() == 0 {
                let next = panel.next.borrow().clone();
                if !next.is_empty() {
                    panel.text.buffer().set_text(&next);
                    return glib::Propagation::Stop;
                }
            }
            let ctrl_v = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) && matches!(key, gtk::gdk::Key::v | gtk::gdk::Key::V);
            let clipboard = panel.text.clipboard();
            if !ctrl_v || !clipboard.formats().contains_type(gtk::gdk::Texture::static_type()) {
                return glib::Propagation::Proceed;
            }
            glib::spawn_future_local(async move {
                match clipboard.read_texture_future().await {
                    Ok(Some(texture)) => panel.attach(&texture),
                    Ok(None) => {}
                    Err(e) => log::warn!("Can't read the pasted picture: {e}"),
                }
            });
            glib::Propagation::Stop
        }));
        panel.text.add_controller(paste);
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
            panel.show_choices(models);
        });
    }

    /// Shows [status] (else keeps what's shown), the conversations, the current one and its title, and
    /// how much of the model's context it leaves.
    pub fn show(&self, status: Option<&Activity>) {
        if let Some(status) = status {
            self.pairing.set_visible(status.pairing.is_some());
            self.asking.set_label(&status.pairing.as_ref().map(|p| format!("{p} wants to connect")).unwrap_or_default());
            *self.activity.borrow_mut() = status.clone();
        }
        let conversations = self.server.conversations();
        let current = self.server.session();
        let activity = self.activity.borrow().clone();
        // Each conversation is its own: only the one the command runs in shows its steps and Stop.
        let here = activity.is_in(current.as_deref());
        self.show_working(if here { &activity.steps } else { &[] });
        let pending = activity.command.as_deref().filter(|_| here);
        self.pending.set_label(pending.unwrap_or_default());
        self.pending.set_visible(pending.is_some());
        let running_here = current.as_ref().is_some_and(|current| activity.running.contains(current));
        self.stop.set_visible(activity.speaking || running_here || (here && activity.task.is_some()));
        if !activity.speaking {
            self.pause.set_active(false);
        }
        self.pause.set_visible(activity.speaking);
        self.show_conversations(&conversations, current.as_deref());
        self.show_tasks();
        let conversation = current.as_deref().and_then(|session| self.server.conversation(session));
        let task = current.as_deref().and_then(|session| self.server.task_of(session)).or_else(|| {
            let viewing = self.viewing.borrow().clone()?;
            if current.is_some() {
                self.viewing.replace(None); // a command was sent: it's a conversation of its own now
                return None;
            }
            self.server.tasks().into_iter().map(|(task, _)| task).find(|task| task.name == viewing)
        });
        let title = match &task {
            Some(task) => task_title(&task.name),
            None => conversation.as_ref().map(chat::title).filter(|title| !title.is_empty()).unwrap_or_else(|| "New conversation".into()),
        };
        self.title.set_label(&title);
        self.title.set_tooltip_text(Some(&title));
        self.branch.set_visible(conversation.is_some()); // a task's too: its copy is a conversation of its own
        self.show_chat(conversation.map(|c| c.entries).unwrap_or_default(), task.map(|task| (task.name, task.about)));
        let context = self.server.context();
        if let Some(context) = context {
            let fill = chat::fill(context, self.server.auto_compact());
            let color = match fill.level {
                "roomy" => theme::READY,
                "filling" => theme::WORKING,
                _ => theme::STOP,
            };
            self.fill.set((fill.share, color));
            self.context.set_tooltip_text(Some(&fill.tip));
            if let Some(bar) = self.context.child() {
                bar.queue_draw();
            }
        }
        self.context.set_visible(context.is_some());
        self.model_name.set_label(&self.running());
    }

    /// The harness and model the next command runs in.
    fn running(&self) -> String {
        format!("{} · {}", self.server.harness().0, self.server.model())
    }

    /// Keeps a pasted picture in a file, to send with the command, and shows it above the entry.
    fn attach(self: &Rc<Self>, texture: &gtk::gdk::Texture) {
        let dir = glib::user_data_dir().join("saambha/attachments");
        let path = dir.join(format!("{}.png", glib::real_time()));
        if let Err(e) = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|()| texture.save_to_png(&path).map_err(|e| e.to_string())) {
            log::error!("Can't keep the pasted picture: {e}");
            return;
        }
        let thumbnail = gtk::Picture::for_paintable(texture);
        thumbnail.set_size_request(48, 48);
        thumbnail.set_content_fit(gtk::ContentFit::Cover);
        let remove = gtk::Button::builder().label("×").tooltip_text("Remove").valign(gtk::Align::Start).build();
        let chip = gtk::Box::builder().spacing(2).build();
        chip.append(&thumbnail);
        chip.append(&remove);
        remove.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, #[weak] chip, #[strong] path, move |_| {
            panel.attached.borrow_mut().retain(|p| *p != path);
            panel.attachments.remove(&chip);
            panel.attachments.set_visible(!panel.attached.borrow().is_empty());
        }));
        self.attachments.append(&chip);
        self.attachments.set_visible(true);
        self.attached.borrow_mut().push(path);
        self.text.grab_focus();
    }

    /// Runs what's typed, with any pictures pasted, as a command, showing it at once; the reply comes with
    /// the history.
    fn send(self: &Rc<Self>) {
        let buffer = self.text.buffer();
        let typed = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).trim().to_string();
        let pictures = std::mem::take(&mut *self.attached.borrow_mut());
        if typed.is_empty() && pictures.is_empty() {
            return;
        }
        buffer.set_text("");
        clear(&self.attachments);
        self.attachments.set_visible(false);
        let text = with_pictures(&typed, &pictures);
        if let Some(empty) = self.chat.first_child().filter(|c| c.has_css_class("empty")) {
            self.chat.remove(&empty);
        }
        self.pending.set_label(&text);
        self.pending.set_visible(true);
        self.scroll_to_end();
        let panel = self.clone();
        glib::spawn_future_local(async move {
            panel.server.send_command(&text, crate::services::Source::Typed).await;
            panel.show(None);
        });
    }

    /// Lists the tasks: each one's name, when it last said something (or that it's running or paused), a dot
    /// if that's new, and a switch for its timer. The one whose conversation is open is selected.
    fn show_tasks(&self) {
        let listed: Vec<_> = self.server.tasks().into_iter()
            .map(|(task, last)| {
                let running = task.running || task.session.as_ref().is_some_and(|session| self.activity.borrow().running.contains(session));
                (task.name, task.session, last, task.on, running, task.about.description)
            }).collect();
        self.tasks_section.set_visible(!listed.is_empty());
        if *self.tasks_listed.borrow() != listed {
            self.tasks.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for (name, session, last, on, running, description) in &listed {
                let row = gtk::Box::builder().spacing(theme::GAP).build();
                if !description.is_empty() {
                    row.set_tooltip_text(Some(description));
                }
                let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                let title = task_title(name);
                text.append(&fitted(gtk::Label::builder().label(&title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build()));
                let state = match (running, on, last) {
                    (true, ..) => "Running".to_string(),
                    (_, Some(false), _) => "Paused".to_string(),
                    (_, _, Some(last)) => chat::when(*last, &now),
                    _ => "Not run yet".to_string(),
                };
                text.append(&gtk::Label::builder().label(state).css_classes(["when"]).xalign(0.0).build());
                row.append(&text);
                let unseen = last.is_some_and(|last| self.seen.borrow().get(name).is_none_or(|seen| last > *seen));
                if unseen {
                    row.append(&gtk::Label::builder().label("●").css_classes(["unread"]).valign(gtk::Align::Center).tooltip_text("Something new").build());
                }
                if *running {
                    row.append(&self.running_mark(session.clone()));
                }
                if let Some(on) = on {
                    let switch = gtk::Switch::builder().active(*on).valign(gtk::Align::Center).tooltip_text("Runs on its schedule").build();
                    let (server, name) = (self.server.clone(), name.clone());
                    switch.connect_state_set(move |_, on| {
                        server.set_task_on(&name, on);
                        glib::Propagation::Proceed
                    });
                    row.append(&switch);
                }
                self.tasks.append(&row);
            }
            *self.tasks_listed.borrow_mut() = listed;
        }
        let current = self.server.session();
        let at = current.and_then(|current| self.tasks_listed.borrow().iter().position(|(_, session, ..)| session.as_deref() == Some(current.as_str())));
        match at.and_then(|at| self.tasks.row_at_index(at as i32)) {
            Some(row) => self.tasks.select_row(Some(&row)),
            None => self.tasks.unselect_all(),
        }
    }

    /// Lists [conversations], [current] (a session) selected.
    fn show_conversations(&self, conversations: &[Conversation], current: Option<&str>) {
        let running = self.activity.borrow().running.clone();
        let listed: Vec<(String, String, f64, bool)> = conversations.iter()
            .map(|c| (c.session.clone(), chat::title(c), c.entries.last().map_or(0.0, |e| e.time), running.contains(&c.session)))
            .collect();
        if *self.listed.borrow() != listed {
            self.conversations.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for (session, title, time, running) in &listed {
                let row = gtk::Box::builder().spacing(theme::GAP).build();
                let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                text.append(&fitted(gtk::Label::builder().label(title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build()));
                text.append(&gtk::Label::builder().label(chat::when(*time, &now)).css_classes(["when"]).xalign(0.0).build());
                row.append(&text);
                if *running {
                    row.append(&self.running_mark(Some(session.clone())));
                }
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

    /// The mark on a sidebar entry while its conversation [session] runs: a spinner, a stop button under
    /// the pointer.
    fn running_mark(&self, session: Option<String>) -> gtk::Button {
        let button = spinner_or_stop();
        let server = self.server.clone();
        button.connect_clicked(move |button| {
            if let Some(session) = &session {
                server.stop(Some(session));
                button.add_css_class("stopping"); // pulses until the run ends and its mark goes
                button.set_sensitive(false);
            }
        });
        button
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

    /// Shows [entries], under what the task is ([about]) if it's a task's conversation.
    fn show_chat(&self, entries: Vec<Entry>, about: Option<TaskCard>) {
        let shown = (entries, about);
        if self.shown.borrow().as_ref() == Some(&shown) {
            return;
        }
        let (entries, about) = shown.clone();
        let next = entries.last().map(|entry| entry.next.clone()).unwrap_or_default();
        self.placeholder.set_label(&if next.is_empty() { PLACEHOLDER.to_string() } else { next.clone() });
        *self.next.borrow_mut() = next;
        let session = entries.first().map(|entry| entry.session.clone()).unwrap_or_default();
        let rows = chat::rows(&entries, &glib::DateTime::now_local().expect("the time now"));
        *self.shown.borrow_mut() = Some(shown);
        clear(&self.chat);
        clear(&self.pinned);
        self.toggle.set_visible(about.is_some());
        if let Some((name, _)) = &about {
            self.fold(name);
        } else {
            self.pinned.set_visible(false);
        }
        let task = about.is_some();
        if let Some((name, about)) = about {
            let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).css_classes(["task-about"]).build();
            let run = gtk::Button::builder().label("Run now").halign(gtk::Align::Start).margin_top(theme::SPACE_XXS).build();
            let (server, task) = (self.server.clone(), name.clone());
            run.connect_clicked(move |button| {
                server.run_task_now(&task);
                button.set_label("Started: its reply shows here");
                button.set_sensitive(false);
            });
            for (text, class) in [(about.description, "title"), (about.schedule, "when"), (about.command, "details")] {
                if !text.is_empty() {
                    card.append(&gtk::Label::builder().label(text).css_classes([class]).xalign(0.0).wrap(true)
                        .wrap_mode(pango::WrapMode::WordChar).selectable(true).focusable(false).build());
                }
            }
            card.append(&run);
            self.pinned.append(&card);
        }
        if rows.is_empty() && !task {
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
                Row::Steps(steps, usage) => taken(&steps, usage.as_ref()).upcast(),
                Row::Reply(text) => bubble("reply", &text).upcast(),
                // A reply's components, drawn; or, from before them, its markdown.
                Row::Details(text, time) => match crate::agent::reply::component(&text) {
                    Some(component) => crate::ui::blocks::widget(&component, &self.actions(&session, time)),
                    None => bubble("details", &text).upcast(),
                },
            };
            self.chat.append(&widget);
        }
        self.chat.append(&self.pending);
        self.chat.append(&self.working);
        self.scroll_to_end();
    }

    /// Shows the card of task [name], or folds it away, as last left, with the toggle to do the other.
    fn fold(&self, name: &str) {
        let collapsed = self.collapsed.load().unwrap_or_default().contains(name);
        self.pinned.set_visible(!collapsed);
        self.toggle.set_child(Some(&icon::new(if collapsed { icon::EXPAND } else { icon::COLLAPSE })));
        self.toggle.set_tooltip_text(Some(if collapsed { "Show the task's details" } else { "Hide the task's details" }));
    }

    /// What using the reply at [time] in [session] does: ticking a check changes it in the history, and
    /// submitting choices does too, then sends the answer as the user's command. What's shown changes
    /// with them, so the reply isn't drawn again for it.
    fn actions(&self, session: &str, time: f64) -> Rc<crate::ui::blocks::Actions> {
        let (server, shown, session) = (self.server.clone(), self.shown.clone(), session.to_string());
        let changed = Rc::new(move |details: String| {
            if let Some((entries, _)) = shown.borrow_mut().as_mut() {
                for entry in entries.iter_mut().filter(|entry| entry.time == time) {
                    entry.details = details.clone();
                }
            }
        });
        let (done, choose) = ((server.clone(), session.clone(), changed.clone()), (server, session, changed));
        Rc::new(crate::ui::blocks::Actions {
            done: Box::new(move |path, ticked| {
                let (server, session, changed) = &done;
                if let Some(details) = server.set_done(session, time, path, ticked) {
                    changed(details);
                }
            }),
            choose: Box::new(move |path, chosen| {
                let (server, session, changed) = &choose;
                let Some((details, answer)) = server.choose(session, time, path, chosen) else { return };
                changed(details);
                let server = server.clone();
                glib::spawn_future_local(async move { server.send_command(&answer, crate::services::Source::Typed).await });
            }),
        })
    }

    /// Lists the current harness's models again and offers them, keeping the keyboard where it is.
    fn refresh_choices(self: &Rc<Self>) {
        let panel = self.clone();
        glib::spawn_future_local(async move {
            let models = panel.server.models().await;
            panel.show_choices(models);
        });
    }

    /// Names the harness, model and effort the next command runs with on the button that offers them.
    fn show_running(&self) {
        let ((harness, _), model, (effort, _)) = (self.server.harness(), self.server.model(), self.server.effort());
        self.model_name.set_label(&self.running());
        self.model.set_tooltip_text(Some(&format!("{harness}, {model}, {effort} effort")));
    }

    /// Offers the harnesses and [models] (the current harness's) to switch to, and a slider for its
    /// efforts, each under its heading; with nothing to switch, the harness and model are only named.
    /// The popup stays open on a switch, so several can be made in a row.
    fn show_choices(self: &Rc<Self>, models: Vec<String>) {
        let ((harness, harnesses), model, (effort, efforts)) = (self.server.harness(), self.server.model(), self.server.effort());
        self.show_running();
        let switchable = harnesses.len() > 1 || !models.is_empty() || efforts.len() > 1;
        self.model_arrow.set_visible(switchable);
        self.model.set_sensitive(switchable);
        clear(&self.models);
        let heading = |text: &str| gtk::Label::builder().label(text).css_classes(["heading"]).halign(gtk::Align::Center).build();
        type Switch = fn(&Rc<Panel>, &str);
        let sections: [(&str, Vec<String>, String, Switch); 2] = [
            ("Harness", harnesses.iter().map(|h| h.to_string()).collect(), harness.to_string(), |panel, harness| {
                panel.server.switch_harness(harness);
                panel.refresh_choices(); // offering its models and efforts
            }),
            ("Model", models, model, |panel, model| {
                let (panel, model) = (panel.clone(), model.to_string());
                glib::spawn_future_local(async move {
                    panel.server.switch_model(&model).await;
                    panel.refresh_choices();
                });
            }),
        ];
        for (title, options, current, switch) in sections {
            if options.is_empty() {
                continue;
            }
            self.models.append(&heading(title));
            for option in options {
                let label = gtk::Label::builder().label(&option).xalign(0.0).build();
                let choice = gtk::Button::builder().child(&label).css_classes(["choice"]).build();
                if option == current {
                    choice.add_css_class("current");
                }
                choice.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| switch(&panel, &option)));
                self.models.append(&choice);
            }
        }
        if efforts.len() > 1 {
            self.models.append(&heading("Effort"));
            let last = (efforts.len() - 1) as f64;
            let slider = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, last, 1.0);
            slider.set_draw_value(false);
            slider.set_round_digits(0);
            slider.add_css_class("effort");
            for (at, name) in efforts.iter().enumerate() {
                slider.add_mark(at as f64, gtk::PositionType::Bottom, Some(name));
            }
            slider.set_value(efforts.iter().position(|e| *e == effort).unwrap_or(0) as f64);
            // Left as it is while it's dragged, so only what's named on the button follows.
            slider.connect_value_changed(glib::clone!(#[weak(rename_to = panel)] self, move |slider| {
                let picked = efforts[slider.value().round() as usize];
                if picked != panel.server.effort().0 {
                    panel.server.switch_effort(picked);
                    panel.show_running();
                }
            }));
            self.models.append(&slider);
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

/// The bar of how full the context is ([fill]: the share used and its colour), with a mark where it's
/// compacted ([auto_compact]).
fn context_bar(fill: Rc<std::cell::Cell<(f64, theme::Rgba)>>, auto_compact: f64) -> gtk::DrawingArea {
    let bar = gtk::DrawingArea::builder().content_width(theme::CONTEXT_BAR_WIDTH).content_height(theme::CONTEXT_MARK_HEIGHT).build();
    bar.set_draw_func(move |_, cr, width, height| {
        let (width, height) = (f64::from(width), f64::from(height));
        let (bar_height, mark_width) = (f64::from(theme::CONTEXT_BAR_HEIGHT), f64::from(theme::CONTEXT_MARK_WIDTH));
        let top = (height - bar_height) / 2.0;
        let paint = |color: theme::Rgba| cr.set_source_rgba(color.red, color.green, color.blue, color.alpha);
        let (share, color) = fill.get();
        paint(theme::CONTROL_HOVER);
        cr.rectangle(0.0, top, width, bar_height);
        let _ = cr.fill();
        paint(color);
        cr.rectangle(0.0, top, width * share, bar_height);
        let _ = cr.fill();
        paint(theme::TEXT_MUTED);
        cr.rectangle(width * auto_compact - mark_width / 2.0, 0.0, mark_width, height);
        let _ = cr.fill();
    });
    bar
}

/// A choice in a popup, its icon before its name.
fn menu_item(strokes: icon::Strokes, label: &str, tooltip: &str) -> gtk::Button {
    let parts = gtk::Box::builder().spacing(theme::SPACE_S).build();
    let mark = icon::new(strokes);
    mark.set_width_request(theme::ICON); // icons of any width, names lined up
    parts.append(&mark);
    parts.append(&gtk::Label::builder().label(label).xalign(0.0).build());
    let button = gtk::Button::builder().child(&parts).css_classes(["item"]).build();
    if !tooltip.is_empty() {
        button.set_tooltip_text(Some(tooltip));
    }
    button
}

fn icon_button(strokes: icon::Strokes, tooltip: &str) -> gtk::Button {
    gtk::Button::builder().child(&icon::new(strokes)).css_classes(["icon"]).tooltip_text(tooltip).build()
}

/// A spinner that fades into a stop button under the pointer, and stays one once it's clicked.
fn spinner_or_stop() -> gtk::Button {
    let marks = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(theme::FADE_MS).build();
    marks.add_named(&gtk::Spinner::builder().spinning(true).build(), Some("running"));
    marks.add_named(&icon::new(icon::STOP), Some("stop"));
    let button = gtk::Button::builder().child(&marks).css_classes(["icon", "running"]).valign(gtk::Align::Center).tooltip_text("Stop").build();
    let hover = gtk::EventControllerMotion::new();
    hover.connect_enter(glib::clone!(#[weak] marks, move |_, _, _| marks.set_visible_child_name("stop")));
    hover.connect_leave(glib::clone!(#[weak] marks, #[weak] button, move |_| if !button.has_css_class("stopping") {
        marks.set_visible_child_name("running");
    }));
    button.add_controller(hover);
    button
}

/// A reply's [steps], folded into one line that opens to list them.
fn taken(steps: &[String], usage: Option<&Usage>) -> gtk::Expander {
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).margin_top(theme::SPACE_S).build();
    for what in steps {
        list.append(&step(what, true));
    }
    let count = match steps.len() {
        1 => "1 step".to_string(),
        n => format!("{n} steps"),
    };
    // the count on the left, how long the run took on the right, with the rest of what it took on hover
    let label = gtk::Box::builder().hexpand(true).build();
    label.append(&gtk::Label::builder().label(count).hexpand(true).xalign(0.0).build());
    if let Some(usage) = usage {
        label.append(&gtk::Label::builder().label(chat::duration(usage)).tooltip_text(chat::took(usage)).build());
    }
    gtk::Expander::builder().label_widget(&label).child(&list).css_classes(["steps"]).build()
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
    let slot = gtk::CenterBox::builder().center_widget(&mark).width_request(theme::ICON).valign(gtk::Align::Center).build();
    let row = gtk::Box::builder().spacing(theme::GAP).build();
    row.append(&slot);
    row.append(&fitted(gtk::Label::builder().label(what).tooltip_text(what).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build()));
    row
}

/// A message: the agent's (reply and details) in markdown, what was said as written.
fn bubble(kind: &str, text: &str) -> gtk::Label {
    let (label, markup) = if kind == "said" { (text.to_string(), false) } else { (crate::ui::markdown::to_pango(text), true) };
    gtk::Label::builder()
        .label(label)
        .use_markup(markup)
        .selectable(true) // to copy from
        .focusable(false) // so opening the chat doesn't select a whole message
        .css_classes([kind])
        .halign(if kind == "said" { gtk::Align::End } else { gtk::Align::Start })
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(BUBBLE_CHARS)
        .build()
}

/// A task's name as a title: "job-search" is "Job search".
fn task_title(name: &str) -> String {
    let mut title = name.replace('-', " ");
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    title
}

/// A command and the pictures pasted into it, which the agent reads from their files.
fn with_pictures(typed: &str, pictures: &[std::path::PathBuf]) -> String {
    if pictures.is_empty() {
        return typed.to_string();
    }
    let files: Vec<String> = pictures.iter().map(|p| p.display().to_string()).collect();
    format!("{typed}\n\n[Pasted pictures, read them to see them: {}]", files.join(", ")).trim().to_string()
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
