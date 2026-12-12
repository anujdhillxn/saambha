//! The chat panel's card: the conversations on the left (unless put away), and beside them what Saambha
//! is doing, the current conversation, a box to type a command in with how much of the model's context
//! it fills and the harness and model under it, and what else can be done about it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::history::Entry;
use crate::status::{Activity, State, Step};
use crate::ui::chat::{self, Row};
use crate::ui::column::Column;
use crate::ui::icon;
use crate::ui::saved::Saved;
use crate::ui::server::{Listing, Server, View};
use crate::ui::theme;
use widgets::{bar, bubble, clear, context_bar, fitted, icon_button, menu_item, spinner_or_stop, step, taken};

mod widgets;

/// A task as listed in the sidebar.
#[derive(PartialEq)]
struct ListedTask {
    name: String,
    /// Its conversation, once it has run.
    session: Option<String>,
    /// When it last said something.
    last: Option<f64>,
    /// Whether its timer is on, if it has one.
    on: Option<bool>,
    running: bool,
    description: String,
}

/// A conversation as listed in the sidebar.
#[derive(PartialEq)]
struct ListedConversation {
    session: String,
    title: String,
    /// The agent whose task it is, if it's one, and whether it's under the conversation that started it.
    agent: Option<String>,
    nested: bool,
    /// When it last said something.
    time: f64,
    running: bool,
}

/// The task a conversation is: its name, and what it is, for the card atop the chat.
type TaskCard = (String, crate::tasks::About);

/// What the chat shows: the conversation's exchanges, and its task's card if it's a task's.
type Shown = (Vec<Entry>, Option<TaskCard>);

const PLACEHOLDER: &str = "Type a command";
/// The most frames [Panel::keep_scroll] waits for the chat to settle at its new width.
const KEEP_SCROLL_FRAMES: u32 = 30;
const POP_OUT: &str = "Pop out";
const POP_IN: &str = "Back to the card";
/// The chat's rows built each time it's scrolled up to the top: about an exchange's worth. The latest
/// are built when a conversation opens, only as many as fill the chat, so a long one opens as quickly as
/// a short one: GTK lays out every row built, in view or not.
const CHAT_BATCH: usize = 4;

/// Where the chat stays while rows come in above what's in view.
#[derive(Clone, Copy)]
enum Anchor {
    /// At its end.
    End,
    /// This far above its end.
    FromEnd(f64),
}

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
    /// Takes the chat out of the card into a window of its own, and back.
    pop: gtk::Button,
    /// In the window's header, where the dot isn't shown: what Saambha is doing, as the dot shows it.
    doing: gtk::Box,
    doing_line: gtk::Label,
    doing_state: Rc<std::cell::Cell<State>>,
    pairing: gtk::Box,
    asking: gtk::Label,
    stop: gtk::Button,
    /// Pauses the reply being spoken, and carries it on.
    pause: gtk::ToggleButton,
    chat: gtk::Box,
    /// The steps of the command being worked on, at the end of the chat.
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
    /// The Tasks section, its list, the tasks listed, and when each was last looked at (kept in
    /// [seen_file]), for the dot on those with something new.
    tasks_section: gtk::Box,
    tasks: gtk::ListBox,
    tasks_listed: RefCell<Vec<ListedTask>>,
    seen: RefCell<std::collections::HashMap<String, f64>>,
    seen_file: Saved<std::collections::HashMap<String, f64>>,
    /// The conversations listed, in order.
    listed: RefCell<Vec<ListedConversation>>,
    shown: Rc<RefCell<Option<Shown>>>,
    /// How many rows of the conversation currently shown are already accounted for (in the chat or [older]).
    shown_rows: std::cell::Cell<usize>,
    /// The conversation shown, and its rows not built yet, those before what the chat shows.
    older: RefCell<(String, Vec<Row>)>,
    /// The remaining pieces of a large reply component being attached a frame at a time.
    pending: RefCell<VecDeque<crate::ui::blocks::Step>>,
    /// A task opened that has no conversation yet (it hasn't run): its card shows over a new conversation.
    viewing: RefCell<Option<String>>,
    /// The conversation the chat shows (None: New conversation), which what's typed goes to.
    current: RefCell<Option<String>>,
    /// The latest of the views asked for: only it is shown, however they come back.
    refreshes: std::cell::Cell<u64>,
    /// The latest refresh shown.
    refreshed: std::cell::Cell<u64>,
    /// The chat being built, a row at a time: once another is shown, the rows left of it are dropped.
    building: std::cell::Cell<u64>,
    /// Whether rows are being built, and how many more of those before what's shown are wanted, past
    /// those that fill the chat.
    filling: std::cell::Cell<bool>,
    wanted: std::cell::Cell<usize>,
    /// Where the chat is kept while they come in, till they're laid out ([releasing]).
    anchor: std::cell::Cell<Option<Anchor>>,
    releasing: std::cell::Cell<bool>,
    /// Last seen adjustment upper and a guard while we adjust scroll, so layout growth doesn't look like a user scroll.
    last_upper: std::cell::Cell<f64>,
    adjusting: std::cell::Cell<bool>,
}

impl Panel {
    /// The card, listing the conversations as kept in [listing]; [close] puts it away, [pop] moves it
    /// into its window or back, [logs] opens the detailed logs, and [resized] is told when its size changes.
    pub fn new(server: Server, listing: Saved<bool>, close: impl Fn() + 'static, pop: impl Fn() + 'static,
               logs: impl Fn() + 'static, resized: impl Fn() + 'static) -> Rc<Self> {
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
        let pop_button = icon_button(icon::POP_OUT, POP_OUT);
        let doing_state = Rc::new(std::cell::Cell::new(State::Ready));
        let disc = gtk::DrawingArea::builder().content_width(theme::ICON).content_height(theme::ICON).valign(gtk::Align::Center).build();
        disc.set_draw_func(glib::clone!(#[strong] doing_state, move |_, cr, width, height| {
            let color = theme::state(doing_state.get());
            let radius = f64::from(width.min(height)) / 4.0;
            cr.arc(f64::from(width) / 2.0, f64::from(height) / 2.0, radius, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(color.red, color.green, color.blue, color.alpha);
            let _ = cr.fill();
        }));
        let doing_line = gtk::Label::builder().css_classes(["doing"]).ellipsize(pango::EllipsizeMode::End).max_width_chars(theme::MODEL_NAME_CHARS).build();
        let doing = gtk::Box::builder().spacing(theme::SPACE_XS).visible(false).build();
        doing.append(&disc);
        doing.append(&doing_line);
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
        let header = bar(&[list_button.clone().upcast(), named.upcast(), doing.clone().upcast(), menu_button.upcast(),
                                pop_button.clone().upcast(), close_button.clone().upcast()]);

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
            .child(&Column::new(&chat))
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
        // The conversation's parts kept a readable width, centred, in a wide window.
        main.append(&header);
        main.append(&Column::new(&pairing));
        main.append(&Column::new(&pinned));
        main.append(&scroller);
        main.append(&Column::new(&footer));
        let card = gtk::Box::builder().css_classes(["card"]).overflow(gtk::Overflow::Hidden).build();
        card.append(&sidebar);
        card.append(&main);

        let panel = Rc::new(Panel {
            server, card, sidebar, conversations, list_button, listing, resized: Box::new(resized), title, pop: pop_button, doing, doing_line, doing_state, pairing, asking, stop, pause, chat, working, working_on: RefCell::new(Vec::new()), activity: RefCell::default(), scroller, branch, pinned, placeholder: suggested, next: RefCell::default(), toggle: toggle.clone(), collapsed: Saved::new(glib::user_data_dir().join("saambha/tasks_collapsed.json")), text, attached: RefCell::new(Vec::new()), attachments, context, fill, model, model_name,
            model_arrow, models, models_popup, listed: RefCell::new(Vec::new()), shown: Rc::default(), shown_rows: Default::default(), older: RefCell::default(), pending: RefCell::default(), viewing: RefCell::new(None), current: RefCell::new(None), refreshes: Default::default(), refreshed: Default::default(), building: Default::default(), filling: Default::default(), wanted: Default::default(), anchor: Default::default(), releasing: Default::default(), last_upper: Default::default(), adjusting: Default::default(),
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
        panel.pop.connect_clicked(move |_| pop());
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
            let task = panel.tasks_listed.borrow().get(row.index() as usize).map(|task| (task.name.clone(), task.session.clone(), task.last));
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
                panel.refresh(|panel, view| panel.show_tasks(view.tasks, view.current.as_deref()));
            }
            glib::ControlFlow::Continue
        }));
        panel.conversations.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let session = panel.listed.borrow().get(row.index() as usize).map(|listed| listed.session.clone());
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
        // The rows before those shown, once scrolled up to, or while what's shown doesn't fill the chat.
        panel.scroller.connect_edge_reached(glib::clone!(#[weak] panel, move |_, edge| {
            if edge == gtk::PositionType::Top {
                panel.wanted.set(panel.wanted.get() + CHAT_BATCH);
                panel.fill();
            }
        }));
        let adjustment = panel.scroller.vadjustment();
        adjustment.connect_changed(glib::clone!(#[weak] panel, move |adjustment| {
            if adjustment.upper() <= adjustment.page_size() {
                panel.fill();
            }
        }));
        // As rows come in above, what's in view stays; scrolled while they do, it's where it's scrolled to.
        adjustment.connect_upper_notify(glib::clone!(#[weak] panel, move |adjustment| {
            panel.last_upper.set(adjustment.upper());
            panel.apply_anchor(adjustment);
            if panel.releasing.replace(false) {
                panel.anchor.set(None);
            }
        }));
        adjustment.connect_value_changed(glib::clone!(#[weak] panel, move |adjustment| {
            // Ignore value changes caused by our own scroll adjustment or by upper growing before upper-notify runs.
            if panel.adjusting.get() || (adjustment.upper() - panel.last_upper.get()).abs() > 0.5 {
                return;
            }
            if panel.anchor.get().is_some() {
                let from_end = adjustment.upper() - adjustment.value();
                panel.anchor.set(Some(if from_end <= adjustment.page_size() + 0.5 { Anchor::End } else { Anchor::FromEnd(from_end) }));
            }
        }));
        panel.stop.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.server.stop(panel.server.open_conversation().as_deref())));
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

    /// Readies the card for its window ([windowed]) or for the stage: its look, the Pop out button, and
    /// what Saambha is doing in the header, which the dot shows otherwise.
    pub fn set_windowed(&self, windowed: bool) {
        let (glyph, tip) = if windowed { (icon::POP_IN, POP_IN) } else { (icon::POP_OUT, POP_OUT) };
        self.pop.set_child(Some(&icon::new(glyph)));
        self.pop.set_tooltip_text(Some(tip));
        self.doing.set_visible(windowed);
        if windowed {
            self.card.add_css_class("windowed");
            self.card.set_size_request(-1, -1);
        } else {
            self.card.remove_css_class("windowed");
        }
    }

    /// Runs [moved], which moves the card elsewhere, keeping where the chat is scrolled to.
    /// The same part of the conversation stays in view, however its rows rewrap at the new width.
    pub fn keep_scroll(&self, moved: impl FnOnce()) {
        let adjustment = self.scroller.vadjustment();
        let anchor = chat::anchor(&rows(&self.chat), adjustment.value());
        moved();
        let Some(anchor) = anchor else { return };
        // Each frame until the rows are laid out at the new width and stay put.
        let (chat, last, frames) = (self.chat.clone(), std::cell::Cell::new(None), std::cell::Cell::new(0));
        self.scroller.add_tick_callback(move |_, _| {
            let target = chat::anchored(&rows(&chat), anchor);
            adjustment.set_value(target);
            frames.set(frames.get() + 1);
            let settled = last.get() == Some(target) && (adjustment.value() - target).abs() < 0.5;
            last.set(Some(target));
            if settled || frames.get() > KEEP_SCROLL_FRAMES { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }

    fn show_listing(&self) {
        let listed = self.sidebar.get_visible();
        self.list_button.set_tooltip_text(Some(if listed { "Hide conversations" } else { "Show conversations" }));
        if listed { self.list_button.add_css_class("on") } else { self.list_button.remove_css_class("on") }
    }

    /// Puts the keyboard in the box to type a command in, the latest of the chat in view, and the
    /// models to switch to up to date.
    pub fn focus(self: &Rc<Self>) {
        self.take_keyboard();
        self.scroll_to_end();
    }

    /// Puts the keyboard in the box to type a command in, leaving the chat where it is, and the models
    /// to switch to up to date.
    pub fn take_keyboard(self: &Rc<Self>) {
        self.text.grab_focus();
        let panel = self.clone();
        glib::spawn_future_local(async move {
            let models = panel.server.models().await;
            panel.show_choices(models);
        });
    }

    /// Shows [status] (else keeps what's shown), the conversations, the current one and its title, and
    /// how much of the model's context it leaves. What's gathered from the history shows once it's read.
    pub fn show(self: &Rc<Self>, status: Option<&Activity>) {
        if let Some(status) = status {
            self.pairing.set_visible(status.pairing.is_some());
            self.asking.set_label(&status.pairing.as_ref().map(|p| format!("{p} wants to connect")).unwrap_or_default());
            *self.activity.borrow_mut() = status.clone();
            let (state, line) = status.look();
            self.doing_state.set(state);
            self.doing_line.set_label(&line);
            self.doing_line.set_tooltip_text(Some(&line));
            if let Some(disc) = self.doing.first_child() {
                disc.queue_draw();
            }
        }
        let current = self.server.open_conversation();
        self.current.replace(current.clone());
        self.show_activity(current.as_deref());
        self.refresh(Panel::show_view);
    }

    /// Whether all that's asked for shows: the latest view gathered and its chat built.
    pub fn settled(&self) -> bool {
        self.refreshed.get() == self.refreshes.get() && !self.filling.get()
    }

    /// What goes on in [current]: its steps, and Stop and Pause.
    fn show_activity(&self, current: Option<&str>) {
        let activity = self.activity.borrow().clone();
        // Each conversation is its own: only the one the command runs in shows its steps and Stop.
        let here = current.and_then(|current| activity.work_in(current));
        self.show_working(here.map_or(&[], |work| &work.steps));
        let running_here = current.is_some_and(|current| activity.running.iter().any(|running| running == current));
        self.stop.set_visible(activity.speaking || running_here || here.is_some());
        if !activity.speaking {
            self.pause.set_active(false);
        }
        self.pause.set_visible(activity.speaking);
    }

    /// Gathers what the panel shows off the main loop, then hands it to [shown], unless a later refresh
    /// was asked for meanwhile.
    fn refresh(self: &Rc<Self>, shown: impl FnOnce(&Rc<Self>, View) + 'static) {
        let refresh = self.refreshes.get() + 1;
        self.refreshes.set(refresh);
        let (panel, viewing) = (self.clone(), self.viewing.borrow().clone());
        glib::spawn_future_local(async move {
            let view = panel.server.view(viewing).await;
            if panel.refreshes.get() == refresh {
                shown(&panel, view);
                panel.refreshed.set(refresh);
            }
        });
    }

    fn show_view(self: &Rc<Self>, view: View) {
        let View { current, listings, tasks, conversation, rows, task, context } = view;
        self.current.replace(current.clone());
        if current.is_some() {
            self.viewing.replace(None); // a command was sent: it's a conversation of its own now
        }
        self.show_activity(current.as_deref());
        self.show_conversations(&listings, current.as_deref());
        self.show_tasks(tasks, current.as_deref());
        let title = match &task {
            Some(task) => task_title(&task.name),
            None => conversation.as_ref().map(chat::title).filter(|title| !title.is_empty()).unwrap_or_else(|| "New conversation".into()),
        };
        self.title.set_label(&title);
        self.title.set_tooltip_text(Some(&title));
        self.branch.set_visible(conversation.is_some()); // a task's too: its copy is a conversation of its own
        self.show_chat(conversation.map(|c| c.entries).unwrap_or_default(), rows, task.map(|task| (task.name, task.about)));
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

    /// Runs what's typed, with any pictures pasted, as a command: it shows with the history, kept as it's
    /// sent, and so does the reply.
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
        let (panel, conversation) = (self.clone(), self.current.borrow().clone());
        glib::spawn_future_local(async move {
            panel.server.send_command(conversation.as_deref(), &text, crate::services::Source::Typed).await;
            panel.show(None);
        });
    }

    /// Lists the tasks: each one's name, when it last said something (or that it's running or paused), a dot
    /// if that's new, and a switch for its timer. The one whose conversation [current] is selected.
    fn show_tasks(&self, tasks: Vec<(crate::tasks::Task, Option<f64>)>, current: Option<&str>) {
        let listed: Vec<_> = tasks.into_iter()
            .map(|(task, last)| {
                let running = task.running || task.conversation.as_ref().is_some_and(|session| self.activity.borrow().running.contains(session));
                ListedTask { name: task.name, session: task.conversation, last, on: task.on, running, description: task.about.description }
            }).collect();
        self.tasks_section.set_visible(!listed.is_empty());
        if *self.tasks_listed.borrow() != listed {
            self.tasks.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for ListedTask { name, session, last, on, running, description } in &listed {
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
        let at = current.and_then(|current| self.tasks_listed.borrow().iter().position(|task| task.session.as_deref() == Some(current)));
        match at.and_then(|at| self.tasks.row_at_index(at as i32)) {
            Some(row) => self.tasks.select_row(Some(&row)),
            None => self.tasks.unselect_all(),
        }
    }

    /// Lists [conversations], [current] (a session) selected.
    fn show_conversations(&self, conversations: &[Listing], current: Option<&str>) {
        let running = self.activity.borrow().running.clone();
        let listed: Vec<ListedConversation> = conversations.iter()
            .map(|Listing { session, title, time, agent, nested }| ListedConversation {
                session: session.clone(), title: title.clone(), agent: agent.clone(), nested: *nested,
                time: *time, running: running.contains(session),
            })
            .collect();
        if *self.listed.borrow() != listed {
            self.conversations.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for ListedConversation { session, title, agent, nested, time, running } in &listed {
                let row = gtk::Box::builder().spacing(theme::GAP).build();
                if *nested {
                    row.set_margin_start(theme::NEST);
                }
                let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                let named = gtk::Box::builder().spacing(theme::SPACE_XS).build();
                if let Some(agent) = agent {
                    named.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
                }
                named.append(&fitted(gtk::Label::builder().label(title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).hexpand(true).build()));
                text.append(&named);
                text.append(&gtk::Label::builder().label(chat::when(*time, &now)).css_classes(["when"]).xalign(0.0).build());
                row.append(&text);
                if *running {
                    row.append(&self.running_mark(Some(session.clone())));
                }
                self.conversations.append(&row);
            }
            *self.listed.borrow_mut() = listed;
        }
        let at = current.and_then(|current| self.listed.borrow().iter().position(|listed| listed.session == current));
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

    /// Shows [entries] (as [rows]), under what the task is ([about]) if it's a task's conversation. Its rows are
    /// built a piece per frame, the latest first, so the panel draws in between.
    fn show_chat(self: &Rc<Self>, entries: Vec<Entry>, rows: Vec<Row>, about: Option<TaskCard>) {
        let shown = (entries, about);
        if self.shown.borrow().as_ref() == Some(&shown) {
            return;
        }
        let next = shown.0.last().map(|entry| entry.next.clone()).unwrap_or_default();
        self.placeholder.set_label(&if next.is_empty() { PLACEHOLDER.to_string() } else { next.clone() });
        *self.next.borrow_mut() = next;
        let session = shown.0.first().map(|entry| entry.session.clone()).unwrap_or_default();
        let about = shown.1.clone();
        let prev_len = self.shown_rows.get();
        let can_append = !session.is_empty()
            && prev_len > 0
            && rows.len() > prev_len
            && self.shown.borrow().as_ref().is_some_and(|(prev_entries, prev_about)| {
                prev_about == &about && entries_extend(prev_entries, &shown.0)
            });
        if can_append {
            let mut rows = rows;
            let tail: Vec<Row> = rows.drain(prev_len..).collect();
            self.shown_rows.set(prev_len + tail.len());
            *self.shown.borrow_mut() = Some(shown);
            let adjustment = self.scroller.vadjustment();
            let at_end = matches!(self.anchor.get(), Some(Anchor::End))
                || adjustment.upper() - adjustment.value() <= adjustment.page_size() + 40.0
                || tail.iter().any(|row| matches!(row, Row::Said(_)));
            for row in tail {
                if let Some(widget) = self.row(row, &session) {
                    self.chat.insert_child_after(&widget, self.working.prev_sibling().as_ref());
                    self.step_pending();
                }
            }
            if at_end {
                self.anchor.set(Some(Anchor::End));
                self.releasing.set(self.pending.borrow().is_empty());
                self.scroll_to_end();
            }
            if !self.pending.borrow().is_empty() {
                self.fill();
            }
            return;
        }
        self.shown_rows.set(rows.len());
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
                        .wrap_mode(pango::WrapMode::WordChar).selectable(true).build());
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
        self.chat.append(&self.working);
        *self.older.borrow_mut() = (session, rows);
        self.pending.borrow_mut().clear();
        self.building.set(self.building.get() + 1);
        self.wanted.set(3); // at least the latest exchange (details, reply, said) even when a reply fills the view
        self.anchor.set(Some(Anchor::End));
        self.releasing.set(false);
        self.filling.set(false);
        self.fill();
    }

    /// Builds the rows before those the chat shows, a piece per frame, till they fill the chat and as
    /// many more as are wanted, keeping what's in view where it is.
    fn fill(self: &Rc<Self>) {
        if self.filling.replace(true) {
            return;
        }
        self.anchor.set(Some(self.anchor.get().unwrap_or_else(|| {
            let adjustment = self.scroller.vadjustment();
            Anchor::FromEnd(adjustment.upper() - adjustment.value())
        })));
        self.releasing.set(false);
        let (building, built) = (self.building.get(), std::cell::Cell::new(false));
        if self.chat.is_mapped() {
            self.chat.add_tick_callback(glib::clone!(#[weak(rename_to = panel)] self, #[upgrade_or] glib::ControlFlow::Break, move |_, _| {
                panel.fill_step(building, &built)
            }));
        } else {
            glib::idle_add_local(glib::clone!(#[weak(rename_to = panel)] self, #[upgrade_or] glib::ControlFlow::Break, move || {
                panel.fill_step(building, &built)
            }));
        }
    }

    /// One frame's worth of building the chat: either one deferred piece of a component or the next row.
    fn fill_step(&self, building: u64, built: &std::cell::Cell<bool>) -> glib::ControlFlow {
        if self.building.get() != building {
            return glib::ControlFlow::Break; // another chat is being built
        }
        if self.step_pending() {
            built.set(true);
            return glib::ControlFlow::Continue;
        }
        let filled = if self.chat.is_mapped() {
            built.get() && self.scroller.height() > 0 && self.chat.height() >= self.scroller.height()
        } else {
            self.scroller.height() > 0 && self.chat.measure(gtk::Orientation::Vertical, self.chat.width()).1 >= self.scroller.height()
        };
        if (filled && self.wanted.get() == 0) || !self.build_older() {
            self.filling.set(false);
            if self.chat.is_mapped() {
                self.apply_anchor(&self.scroller.vadjustment());
                self.anchor.set(None);
                self.releasing.set(false);
            } else if built.get() {
                // Kept till the rows built are laid out (off-screen tests).
                self.releasing.set(true);
            } else {
                self.anchor.set(None);
            }
            return glib::ControlFlow::Break;
        }
        built.set(true);
        self.wanted.set(self.wanted.get().saturating_sub(1));
        glib::ControlFlow::Continue
    }

    /// Runs the next deferred piece of the component being built, if any.
    fn step_pending(&self) -> bool {
        let Some(step) = self.pending.borrow_mut().pop_front() else { return false };
        let mut sub = VecDeque::new();
        step.run(&mut sub);
        let mut pending = self.pending.borrow_mut();
        for s in sub.into_iter().rev() {
            pending.push_front(s);
        }
        true
    }

    /// Builds the row before those the chat shows; none left, and it says so.
    fn build_older(&self) -> bool {
        let (session, row) = {
            let mut older = self.older.borrow_mut();
            let Some(row) = older.1.pop() else { return false };
            (older.0.clone(), row)
        };
        if let Some(widget) = self.row(row, &session) {
            self.chat.prepend(&widget);
            self.step_pending();
        }
        true
    }

    /// The widget [row] of [session] shows as, if any.
    fn row(&self, row: Row, session: &str) -> Option<gtk::Widget> {
        Some(match row {
            Row::When(time) => gtk::Label::builder().label(time).css_classes(["when"]).build().upcast(),
            Row::Said(text) => bubble("said", &text).upcast(),
            Row::Steps(steps, usage) => taken(&steps, usage.as_ref()).upcast(),
            Row::Reply(text) => bubble("reply", &text).upcast(),
            Row::Details(text, time) => {
                let component = crate::agent::reply::component(&text)?;
                let (widget, steps) = crate::ui::blocks::start(&component, &self.actions(session, time));
                self.pending.borrow_mut().extend(steps);
                widget
            }
        })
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
                let (server, session) = (server.clone(), session.clone());
                glib::spawn_future_local(async move { server.send_command(Some(&session), &answer, crate::services::Source::Typed).await });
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

    /// Moves [adjustment] to [self.anchor] without tripping the user-scroll handler.
    fn apply_anchor(&self, adjustment: &gtk::Adjustment) {
        self.adjusting.set(true);
        match self.anchor.get() {
            Some(Anchor::End) => adjustment.set_value((adjustment.upper() - adjustment.page_size()).max(0.0)),
            Some(Anchor::FromEnd(from_end)) => adjustment.set_value((adjustment.upper() - from_end).max(0.0)),
            None => {}
        }
        self.adjusting.set(false);
    }

    /// Scrolls to the end once the chat's laid out.
    fn scroll_to_end(&self) {
        let adjustment = self.scroller.vadjustment();
        glib::idle_add_local_once(move || adjustment.set_value((adjustment.upper() - adjustment.page_size()).max(0.0)));
    }
}

/// Where each of [chat]'s rows shown is, down it: its top and its height.
fn rows(chat: &gtk::Box) -> Vec<(f64, f64)> {
    let mut rows = Vec::new();
    let mut child = chat.first_child();
    while let Some(row) = child {
        if row.is_visible() && let Some(bounds) = row.compute_bounds(chat) {
            rows.push((f64::from(bounds.y()), f64::from(bounds.height())));
        }
        child = row.next_sibling();
    }
    rows
}

/// Whether [next] is the same conversation as [prev] with only new entries or a completed reply at the end.
fn entries_extend(prev: &[Entry], next: &[Entry]) -> bool {
    let Some((prev_last, prev_init)) = prev.split_last() else { return false };
    if next.len() < prev.len() || next[..prev_init.len()] != *prev_init {
        return false;
    }
    let next_at = &next[prev_init.len()];
    next_at.session == prev_last.session
        && next_at.time == prev_last.time
        && next_at.automatic == prev_last.automatic
        && next_at.said == prev_last.said
        && (prev_last.steps.is_empty() && prev_last.usage.is_none() || (prev_last.steps == next_at.steps && prev_last.usage == next_at.usage))
        && (prev_last.reply.is_empty() || prev_last.reply == next_at.reply)
        && (prev_last.details.is_empty() || prev_last.details == next_at.details)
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
