//! The chat panel's card: the conversations on the left (unless put away), and beside them what Saambha
//! is doing, the current conversation, a box to type a command in with how much of the model's context
//! it fills and the harness and model under it, and what else can be done about it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::agents::team::Worker;
use crate::history::Entry;
use crate::status::{Activity, State, Step, Watching, Work};
use crate::ui::chat::{self, Row};
use crate::ui::column::Column;
use crate::ui::dot;
use crate::ui::icon;
use crate::ui::saved::Saved;
use crate::ui::server::{Listing, SubtaskRun, Server, TaskListing, TaskRun, View};
use crate::ui::theme;
use agents::AgentsSection;
pub use toast::{Toast, ToastAction};
use widgets::{bar, bubble, clear, context_bar, drag_mark, fitted, icon_button, menu_item, set_menu_item_label, working_or_stop, step, taken, watch_row};

mod agents;
mod drafts;
mod toast;
mod widgets;

/// What the sidebar shows, picked on the rail left of it.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Conversations,
    Tasks,
    Agents,
}

impl Section {
    const ALL: [Section; 3] = [Section::Conversations, Section::Tasks, Section::Agents];

    fn name(self) -> &'static str {
        match self {
            Section::Conversations => "Conversations",
            Section::Tasks => "Tasks",
            Section::Agents => "Agents",
        }
    }

    fn icon(self) -> icon::Strokes {
        match self {
            Section::Conversations => icon::CHATS,
            Section::Tasks => icon::TASKS,
            Section::Agents => icon::AGENTS,
        }
    }
}

/// A task as listed in the sidebar.
#[derive(PartialEq)]
struct ListedTask {
    name: String,
    /// Its run conversations, oldest first, then the subtasks they started.
    sessions: Vec<String>,
    /// Those of [sessions] running now.
    running_sessions: Vec<String>,
    /// When its latest finished run ran.
    last: Option<f64>,
    /// Whether its timer is on, if it has one.
    on: Option<bool>,
    running: bool,
    mark: Mark,
    description: String,
}

impl ListedTask {
    /// [listing] as the sidebar lists it, running while it or any of its conversations is.
    fn of(listing: TaskListing, activity: &Activity) -> ListedTask {
        let TaskListing { task, last, subtasks } = listing;
        let sessions: Vec<String> = task.runs.into_iter().chain(subtasks).collect();
        let running_sessions: Vec<String> = sessions.iter().filter(|session| activity.running.contains(*session)).cloned().collect();
        let running = task.running || !running_sessions.is_empty();
        let mark = Mark::of_many(activity, &sessions, running);
        ListedTask { name: task.name, sessions, running_sessions, last, on: task.on, running, mark, description: task.about.description }
    }
}

/// Whether [session] is one of [tasks]': those are kept, neither pinned nor deleted.
fn of_a_task(tasks: &[ListedTask], session: &str) -> bool {
    tasks.iter().any(|task| task.sessions.iter().any(|s| s == session))
}

/// A conversation as listed in the sidebar.
#[derive(Debug, PartialEq)]
struct ListedConversation {
    session: String,
    title: String,
    /// The agent whose task it is, if it's a standalone agent conversation.
    agent: Option<String>,
    /// When it last said something.
    time: f64,
    mark: Mark,
    pinned: bool,
    /// Number of subtask conversations nested under this parent.
    subtask_count: usize,
    /// Whether any subtask conversation nested under this parent is running.
    subtasks_running: bool,
    /// Whether this parent's subtask accordion is expanded.
    expanded: bool,
}

/// A subtask conversation listed under its expanded parent in the sidebar.
#[derive(Debug, PartialEq)]
struct ListedSubtask {
    session: String,
    /// The agent it's handed to, if it's an agent's.
    agent: Option<String>,
    title: String,
    running: bool,
    mark: Mark,
}

/// A row in the sidebar's Conversations list: a section heading, a conversation, or a nested subtask.
#[derive(Debug, PartialEq)]
enum SidebarRow {
    Heading(&'static str),
    Conversation(ListedConversation),
    Subtask(ListedSubtask),
}

/// The mark on a sidebar entry: none, a working indicator while only watched commands run in its conversation, or a
/// working indicator that stops the run under the pointer while one goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Idle,
    Watched,
    Running,
}

impl Mark {
    /// The mark for [session], [running] if a run goes on in it.
    fn of(activity: &Activity, session: Option<&str>, running: bool) -> Mark {
        let watched = session.is_some_and(|session| !activity.watching_in(session).is_empty());
        match (running, watched) {
            (true, _) => Mark::Running,
            (false, true) => Mark::Watched,
            (false, false) => Mark::Idle,
        }
    }

    /// The mark for a task with [sessions], [running] if any run goes on.
    fn of_many(activity: &Activity, sessions: &[String], running: bool) -> Mark {
        let watched = sessions.iter().any(|session| !activity.watching_in(session).is_empty());
        match (running, watched) {
            (true, _) => Mark::Running,
            (false, true) => Mark::Watched,
            (false, false) => Mark::Idle,
        }
    }
}

/// What the chat pane currently shows: either a conversation or a task's run list.
#[derive(PartialEq)]
enum Shown {
    Conversation {
        entries: Vec<Entry>,
        run_task: Option<String>,
    },
    Task {
        name: String,
        about: crate::tasks::About,
        runs: Vec<TaskRun>,
        /// Those of its runs and their subtasks running now.
        running: Vec<String>,
    },
}

const PLACEHOLDER: &str = "Type a command";
/// The most frames [Panel::keep_scroll] waits for the chat to settle at its new width.
const KEEP_SCROLL_FRAMES: u32 = 30;
const POP_OUT: &str = "Pop out";
const POP_IN: &str = "Back to the card";
/// The chat's rows built at a time: the latest when a conversation opens, the ones before as it's
/// scrolled up to (or while what's shown doesn't fill the chat), so a long conversation opens as
/// quickly as a short one. About an exchange's worth: GTK lays out every row built, in view or not, and
/// a long reply takes tens of milliseconds.
const CHAT_BATCH: usize = 4;

pub struct Panel {
    server: Server,
    card: gtk::Box,
    sidebar: gtk::Box,
    /// The sidebar's sections, one shown at a time; the rail's buttons for them, in [Section::ALL]'s
    /// order; and the one shown, or last shown while the sidebar is put away.
    sections: gtk::Stack,
    rail: [gtk::Button; 3],
    agents: Rc<AgentsSection>,
    section: std::cell::Cell<Section>,
    /// On the Tasks button while a task has something unread.
    tasks_mark: gtk::Box,
    conversations: gtk::ListBox,
    list_button: gtk::Button,
    /// Whether the sidebar is open, kept for next time.
    listing: Saved<bool>,
    resized: Box<dyn Fn()>,
    title: gtk::Label,
    /// Takes the chat out of the card into a window of its own, and back.
    pop: gtk::Button,
    /// Closes the card; hidden in the window, whose title bar closes it.
    close: gtk::Button,
    /// The header, which is the window's title bar while the chat is in it: held by [handle] there.
    header: gtk::Box,
    /// Lets the header move and maximize the window: only there, as on the stage it would move the stage.
    handle: gtk::WindowHandle,
    /// The window's minimize, maximize and close buttons, at the header's end while the chat is in it.
    controls: [gtk::Button; 3],
    /// In the window's header, where the dot isn't shown: a coloured dot or running-count badge for what Saambha is doing.
    doing: gtk::DrawingArea,
    doing_state: Rc<std::cell::Cell<(State, usize)>>,
    pairing: gtk::Box,
    asking: gtk::Label,
    stop: gtk::Button,
    /// Pauses the reply being spoken, and carries it on.
    pause: gtk::ToggleButton,
    chat: gtk::Box,
    /// The steps of the command being worked on, at the end of the chat.
    working: gtk::Box,
    working_on: RefCell<Vec<Step>>,
    /// The background commands being watched in this conversation, at the end of the chat.
    watching: gtk::Box,
    watching_on: RefCell<Vec<Watching>>,
    /// What's going on, as last told: its steps show only in the conversation they're in.
    activity: RefCell<Activity>,
    scroller: gtk::ScrolledWindow,
    /// Whether the chat's end is in view, so it's kept there as the chat grows.
    stick: Rc<std::cell::Cell<bool>>,
    /// How far from the chat's end the view was when older rows were added above it, to keep it there.
    anchor: Rc<std::cell::Cell<Option<f64>>>,
    /// Whether [Panel::show_older] is waiting for the chat to be laid out.
    loading: Rc<std::cell::Cell<bool>>,
    /// Opens a copy of the conversation: there for one that's said something and isn't a task's.
    branch: gtk::Button,
    /// Pins or unpins the open regular conversation.
    pin_item: gtk::Button,
    /// Deletes the open regular conversation (with Undo via [toast]).
    delete_item: gtk::Button,
    /// Right-click context menu shared across sidebar conversation rows.
    row_menu: gtk::Popover,
    row_menu_pin: gtk::Button,
    row_menu_target: RefCell<Option<(String, String)>>,
    /// Generic floating toast overlay at the bottom of the conversation pane.
    toast: Rc<Toast>,
    /// Pinned conversation session IDs, kept across restarts.
    pinned_sessions: RefCell<HashSet<String>>,
    pinned_file: Saved<HashSet<String>>,
    /// Conversations hidden pending Undo dismissal before permanent history removal.
    pending_deletes: RefCell<HashSet<String>>,
    /// Parent conversation sessions whose nested subtasks accordion is expanded in the sidebar.
    expanded_conversations: RefCell<HashSet<String>>,
    /// Task run sessions whose nested subtasks accordion is expanded in the task view.
    expanded_task_runs: RefCell<HashSet<String>>,
    /// Sessions of subtask conversations nested under a parent in Conversations (neither pinned nor deleted).
    nested_subtasks: RefCell<HashSet<String>>,
    /// Above the chat, not scrolled with it: a task's details card, or a back link on a task run.
    pinned: gtk::Box,
    /// The command composer at the bottom, hidden while viewing a task's run list.
    footer: gtk::Box,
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
    drafts: RefCell<drafts::Drafts>,
    /// How full the model's context is: clicked, it compacts the conversation; its mark is dragged to
    /// set where conversations are compacted.
    context: gtk::Button,
    /// What the bar draws: the share used, and its colour.
    fill: Rc<std::cell::Cell<(f64, theme::Rgba)>>,
    /// Where on the bar its mark is: the share of the context past which conversations are compacted.
    mark: Rc<std::cell::Cell<f64>>,
    /// The context the bar shows, if any.
    shown_context: std::cell::Cell<Option<crate::agent::Context>>,
    model: gtk::Button,
    model_name: gtk::Label,
    model_arrow: gtk::Label,
    models: gtk::Box,
    models_popup: gtk::Popover,
    /// Whether main Saambha has harnesses, models or efforts to switch between.
    switchable: std::cell::Cell<bool>,
    /// Who works on the conversation shown, if it's an agent's task.
    worker: RefCell<Option<Worker>>,
    /// The tasks' list, the tasks listed, and when each was last looked at (kept in [seen_file]), for
    /// the dot on those with something new.
    tasks: gtk::ListBox,
    tasks_listed: RefCell<Vec<ListedTask>>,
    seen: RefCell<std::collections::HashMap<String, f64>>,
    seen_file: Saved<std::collections::HashMap<String, f64>>,
    /// The rows listed in the Conversations list, in order.
    listed: RefCell<Vec<SidebarRow>>,
    shown: Rc<RefCell<Option<Shown>>>,
    /// The rows of the conversation shown, built or not.
    shown_rows: Rc<RefCell<Vec<Row>>>,
    /// The conversation shown, and its rows not built yet, those before what the chat shows.
    older: RefCell<(String, Vec<Row>)>,
    /// A task opened from the sidebar, showing its details card and run list.
    viewing: RefCell<Option<String>>,
    /// The conversation the chat shows (None: New conversation), which what's typed goes to.
    current: RefCell<Option<String>>,
    /// The conversation whose messages are rendered in [chat] (None before the first view).
    rendered: RefCell<Option<Option<String>>>,
    /// Title of the currently shown conversation, for the header menu's Delete toast.
    current_title: RefCell<String>,
    /// The latest of the views asked for: only it is shown, however they come back.
    refreshes: std::cell::Cell<u64>,
    /// The latest refresh shown.
    refreshed: std::cell::Cell<u64>,
}

impl Panel {
    /// The card, its sidebar open or not as kept in [listing]; [close] puts it away, [pop] moves it
    /// into its window or back, [logs] opens the detailed logs, and [resized] is told when its size changes.
    pub fn new(server: Server, listing: Saved<bool>, close: impl Fn() + 'static, pop: impl Fn() + 'static,
               logs: impl Fn() + 'static, resized: impl Fn() + 'static) -> Rc<Self> {
        let seen_file = Saved::new(glib::user_data_dir().join("saambha/tasks_seen.json"));
        let pinned_file: Saved<HashSet<String>> = listing.sibling("pinned.json");
        let conversations = gtk::ListBox::builder().css_classes(["conversations"]).build();
        conversations.set_placeholder(Some(&gtk::Label::builder().label("No conversations yet").css_classes(["empty"]).margin_top(theme::SPACE_L).build()));
        let sidebar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sidebar"]).width_request(theme::SIDEBAR_WIDTH)
            .hexpand(false) // its width, however its rows expand: opening it mustn't narrow the conversation
            .visible(listing.load().unwrap_or(true)).build();
        let tasks = gtk::ListBox::builder().css_classes(["conversations"]).build();
        tasks.set_placeholder(Some(&gtk::Label::builder().label("No tasks yet").css_classes(["empty"]).margin_top(theme::SPACE_L).build()));
        let new_button = icon_button(icon::NEW, "New conversation");
        let sections = gtk::Stack::builder().vexpand(true).build();
        let agents = AgentsSection::new(server.clone());
        let scrolled = |list: &gtk::ListBox| gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(list).build();
        for (section, content, extra) in [(Section::Conversations, scrolled(&conversations), Some(new_button.clone().upcast::<gtk::Widget>())),
                                          (Section::Tasks, scrolled(&tasks), None), (Section::Agents, agents.root.clone(), None)] {
            let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
            let title = gtk::Label::builder().label(section.name()).css_classes(["sidebar-title"]).xalign(0.0).hexpand(true).build();
            page.append(&bar(&std::iter::once(title.upcast()).chain(extra).collect::<Vec<_>>()));
            page.append(&content);
            sections.add_named(&page, Some(section.name()));
        }
        sidebar.append(&sections);
        let rail = Section::ALL.map(|section| {
            let button = icon_button(section.icon(), section.name());
            button.set_halign(gtk::Align::Center);
            button.update_property(&[gtk::accessible::Property::Label(section.name())]);
            button
        });
        let tasks_mark = gtk::Box::builder().css_classes(["mark"]).width_request(theme::MARK).height_request(theme::MARK)
            .halign(gtk::Align::End).valign(gtk::Align::Start).can_target(false).visible(false).build();
        let [_, tasks_button, _] = &rail;
        let marked = gtk::Overlay::builder().child(&icon::new(icon::TASKS)).can_target(false).build();
        marked.add_overlay(&tasks_mark);
        tasks_button.set_child(Some(&marked));
        let rail_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["rail"]).spacing(theme::RAIL_GAP)
            .width_request(theme::RAIL_WIDTH).hexpand(false).build();
        for button in &rail {
            rail_box.append(button);
        }

        let title = fitted(gtk::Label::builder().css_classes(["title"]).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        let list_button = icon_button(icon::CONVERSATIONS, "");
        let menu_button = icon_button(icon::MENU, "Menu");
        let pin_item = menu_item(icon::PIN, "Pin", "Pin this conversation to the top");
        pin_item.set_visible(false);
        let branch = menu_item(icon::BRANCH, "Branch", "Carry on in a copy of this conversation");
        branch.set_visible(false);
        let delete_item = menu_item(icon::DELETE, "Delete", "Delete this conversation");
        delete_item.add_css_class("danger");
        delete_item.set_visible(false);
        let logs_button = menu_item(icon::LOGS, "Detailed logs", "");
        let menu_items = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        menu_items.append(&pin_item);
        menu_items.append(&branch);
        menu_items.append(&delete_item);
        menu_items.append(&logs_button);
        // Below the button and lined up with its right edge, like the models' popup above the model.
        let menu = gtk::Popover::builder().child(&menu_items).css_classes(["menu"]).position(gtk::PositionType::Bottom)
            .halign(gtk::Align::End).has_arrow(false).build();
        menu.set_parent(&menu_button);
        menu_button.connect_clicked(glib::clone!(#[weak] menu, move |_| menu.popup()));

        let row_menu_pin = menu_item(icon::PIN, "Pin", "Pin this conversation to the top");
        let row_menu_delete = menu_item(icon::DELETE, "Delete", "Delete this conversation");
        row_menu_delete.add_css_class("danger");
        let row_menu_items = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        row_menu_items.append(&row_menu_pin);
        row_menu_items.append(&row_menu_delete);
        let row_menu = gtk::Popover::builder().child(&row_menu_items).css_classes(["menu"]).has_arrow(false).build();
        row_menu.set_parent(&sidebar);
        let close_button = icon_button(icon::CLOSE, "Close");
        let pop_button = icon_button(icon::POP_OUT, POP_OUT);
        let doing_state = Rc::new(std::cell::Cell::new((State::Ready, 0)));
        let doing = gtk::DrawingArea::builder()
            .content_width(theme::ICON)
            .content_height(theme::ICON)
            .valign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Img)
            .visible(false)
            .build();
        doing.set_draw_func(glib::clone!(#[strong] doing_state, move |_, cr, width, height| {
            let (state, running) = doing_state.get();
            let (cx, cy, size) = (f64::from(width) / 2.0, f64::from(height) / 2.0, f64::from(width.min(height)));
            if state == State::Working && let Some(count) = dot::badge_text(running) {
                dot::draw_badge(cr, cx, cy, size / 2.0 - 0.5, &count);
                return;
            }
            let color = theme::state(state);
            cr.arc(cx, cy, size / 4.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(color.red, color.green, color.blue, color.alpha);
            let _ = cr.fill();
        }));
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
        let controls = [icon_button(icon::MINIMIZE, "Minimize"), icon_button(icon::MAXIMIZE, "Maximize"), icon_button(icon::QUIT, "Close the window")];
        let mut parts: Vec<gtk::Widget> = vec![list_button.clone().upcast(), named.upcast(), doing.clone().upcast(), menu_button.upcast(),
                                               pop_button.clone().upcast(), close_button.clone().upcast()];
        parts.extend(controls.iter().map(|button| button.clone().upcast()));
        let header = bar(&parts);
        let [minimize, maximize, quit] = &controls;
        let window = |button: &gtk::Button| button.root().and_downcast::<gtk::Window>().expect("the header is in a window");
        minimize.connect_clicked(move |button| window(button).minimize());
        maximize.connect_clicked(move |button| {
            let window = window(button);
            window.set_maximized(!window.is_maximized());
        });
        quit.connect_clicked(move |button| window(button).close());
        for button in &controls {
            button.set_visible(false);
        }

        let asking = fitted(gtk::Label::builder().hexpand(true).xalign(0.0).wrap(true).build());
        let deny = gtk::Button::with_label("Deny");
        let allow = gtk::Button::builder().label("Allow").css_classes(["primary"]).build();
        let pairing = gtk::Box::builder().css_classes(["pairing"]).spacing(theme::GAP).visible(false).build();
        pairing.append(&asking);
        pairing.append(&deny);
        pairing.append(&allow);

        let chat = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["chat"]).spacing(theme::SPACE_S).build();
        let working = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        let watching = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        chat.append(&working);
        chat.append(&watching);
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
        let mark = Rc::new(std::cell::Cell::new(server.auto_compact()));
        let context = gtk::Button::builder().child(&context_bar(fill.clone(), mark.clone())).css_classes(["context"])
            .valign(gtk::Align::Center).visible(false).build();
        context.update_property(&[gtk::accessible::Property::Label("Context")]);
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
        let toast = Toast::new();
        let pane = gtk::Overlay::builder().child(&scroller).vexpand(true).build();
        pane.add_overlay(toast.widget());
        // The conversation's parts kept a readable width, centred, in a wide window.
        main.append(&Column::new(&pairing));
        main.append(&Column::new(&pinned));
        main.append(&pane);
        main.append(&Column::new(&footer));
        let body = gtk::Box::builder().css_classes(["body"]).vexpand(true).build();
        body.append(&rail_box);
        body.append(&sidebar);
        body.append(&main);
        // The header spans the card, above the conversations as well as the conversation.
        header.add_css_class("header");
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card"]).overflow(gtk::Overflow::Hidden).build();
        card.append(&header);
        card.append(&body);
        let handle = gtk::WindowHandle::new();

        let panel = Rc::new(Panel {
            server, card, sidebar, sections, rail, agents, section: std::cell::Cell::new(Section::Conversations), tasks_mark, conversations, list_button, listing, resized: Box::new(resized), title, pop: pop_button, close: close_button.clone(), header, handle, controls, doing, doing_state, pairing, asking, stop, pause, chat, working, working_on: RefCell::new(Vec::new()), watching, watching_on: RefCell::new(Vec::new()), activity: RefCell::default(), scroller, stick: Rc::new(std::cell::Cell::new(true)), anchor: Rc::default(), loading: Rc::default(), branch, pin_item, delete_item, row_menu, row_menu_pin, row_menu_target: RefCell::new(None), toast, pinned_sessions: RefCell::new(pinned_file.load().unwrap_or_default()), pinned_file, pending_deletes: RefCell::new(HashSet::new()), expanded_conversations: RefCell::new(HashSet::new()), expanded_task_runs: RefCell::new(HashSet::new()), nested_subtasks: RefCell::new(HashSet::new()), pinned, footer, placeholder: suggested, next: RefCell::default(), toggle: toggle.clone(), collapsed: Saved::new(glib::user_data_dir().join("saambha/tasks_collapsed.json")), text, attached: RefCell::new(Vec::new()), attachments, drafts: RefCell::default(), context, fill, mark, shown_context: std::cell::Cell::default(), model, model_name,
            model_arrow, models, models_popup, switchable: Default::default(), worker: RefCell::default(), listed: RefCell::new(Vec::new()), shown: Rc::default(), shown_rows: Rc::default(), older: RefCell::default(), viewing: RefCell::new(None), current: RefCell::new(None), rendered: RefCell::new(None), current_title: RefCell::new(String::new()), refreshes: Default::default(), refreshed: Default::default(),
            seen: RefCell::new(seen_file.load().unwrap_or_default()), seen_file, tasks, tasks_listed: RefCell::new(Vec::new()),
        });
        panel.show_sidebar();
        panel.list_button.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.set_listed(!panel.sidebar.get_visible())));
        for (button, section) in panel.rail.iter().zip(Section::ALL) {
            button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
                let close = panel.sidebar.get_visible() && panel.section.get() == section;
                panel.section.set(section);
                panel.set_listed(!close);
            }));
        }
        close_button.connect_clicked(move |_| close());
        panel.pop.connect_clicked(move |_| pop());
        logs_button.connect_clicked(glib::clone!(#[weak] menu, move |_| {
            menu.popdown();
            logs();
        }));
        let bar = panel.context.child().and_downcast::<gtk::DrawingArea>().expect("the context bar");
        let dragged = drag_mark(&bar, panel.mark.clone(), glib::clone!(#[weak] panel, move |to| {
            panel.mark.set(to);
            panel.show_context();
        }), glib::clone!(#[weak] panel, move |to| panel.server.set_auto_compact(to)));
        panel.context.connect_clicked(glib::clone!(#[weak] panel, move |_| if !dragged.get() {
            panel.server.compact();
        }));
        panel.toggle.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            let Some(name) = panel.shown.borrow().as_ref().and_then(|shown| match shown {
                Shown::Task { name, .. } => Some(name.clone()),
                Shown::Conversation { .. } => None,
            }) else { return };
            let mut collapsed = panel.collapsed.load().unwrap_or_default();
            if !collapsed.remove(&name) {
                collapsed.insert(name.clone());
            }
            panel.collapsed.save(&collapsed);
            panel.fold(&name);
        }));
        panel.pin_item.connect_clicked(glib::clone!(#[weak] panel, #[weak] menu, move |_| {
            menu.popdown();
            if let Some(session) = panel.current.borrow().clone() {
                panel.toggle_pin(&session);
            }
        }));
        panel.branch.connect_clicked(glib::clone!(#[weak] panel, #[weak] menu, move |_| {
            menu.popdown();
            panel.server.branch();
            panel.show(None);
            panel.focus();
        }));
        panel.delete_item.connect_clicked(glib::clone!(#[weak] panel, #[weak] menu, move |_| {
            menu.popdown();
            if let Some(session) = panel.current.borrow().clone() {
                let title = panel.current_title.borrow().clone();
                panel.delete_conversation(session, title);
            }
        }));
        panel.row_menu_pin.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.row_menu.popdown();
            if let Some((session, _)) = panel.row_menu_target.borrow().clone() {
                panel.toggle_pin(&session);
            }
        }));
        row_menu_delete.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.row_menu.popdown();
            if let Some((session, title)) = panel.row_menu_target.borrow().clone() {
                panel.delete_conversation(session, title);
            }
        }));
        new_button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.viewing.replace(None);
            panel.server.new_conversation();
            panel.show(None);
            panel.focus();
        }));
        panel.tasks.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let task = panel.tasks_listed.borrow().get(row.index() as usize).map(|task| (task.name.clone(), task.last));
            let Some((name, last)) = task else { return };
            panel.open_task(&name, last);
        }));
        // Tasks run on their own: look for what they've said now and then.
        // The whole view, as a refresh of its own would drop one already asked for.
        glib::timeout_add_seconds_local(10, glib::clone!(#[weak] panel, #[upgrade_or] glib::ControlFlow::Break, move || {
            if panel.card.is_mapped() {
                panel.show(None);
            }
            glib::ControlFlow::Continue
        }));
        panel.conversations.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let session = panel.listed.borrow().get(row.index() as usize).and_then(|item| match item {
                SidebarRow::Conversation(listed) => Some(listed.session.clone()),
                SidebarRow::Subtask(listed) => Some(listed.session.clone()),
                SidebarRow::Heading(_) => None,
            });
            if let Some(session) = session {
                panel.viewing.replace(None);
                panel.server.resume(&session);
                panel.show(None);
                panel.focus();
            }
        }));
        let right_click = gtk::GestureClick::builder().button(3).build();
        right_click.connect_pressed(glib::clone!(#[weak] panel, move |_, _, x, y| {
            let Some(row) = panel.conversations.row_at_y(y as i32) else { return };
            let target = panel.listed.borrow().get(row.index() as usize).and_then(|item| match item {
                SidebarRow::Conversation(c) => Some((c.session.clone(), c.title.clone(), c.pinned)),
                SidebarRow::Subtask(_) | SidebarRow::Heading(_) => None,
            });
            let Some((session, title, is_pinned)) = target else { return };
            set_menu_item_label(&panel.row_menu_pin, if is_pinned { "Unpin" } else { "Pin" });
            panel.row_menu_target.replace(Some((session, title)));
            let point = panel.conversations
                .compute_point(&panel.sidebar, &gtk::graphene::Point::new(x as f32, y as f32))
                .map(|p| (p.x() as i32, p.y() as i32))
                .unwrap_or((x as i32, y as i32));
            panel.row_menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(point.0, point.1, 1, 1)));
            panel.row_menu.popup();
        }));
        panel.conversations.add_controller(right_click);
        for (button, allowed) in [(allow, true), (deny, false)] {
            let server = panel.server.clone();
            button.connect_clicked(move |_| server.answer_pairing(allowed));
        }
        // The rows before those shown, once scrolled up to, or while what's shown doesn't fill the chat.
        panel.scroller.connect_edge_reached(glib::clone!(#[weak] panel, move |_, edge| {
            if edge == gtk::PositionType::Top {
                panel.show_older();
            }
        }));
        let adjustment = panel.scroller.vadjustment();
        adjustment.connect_changed(glib::clone!(#[weak] panel, move |adjustment| {
            if adjustment.upper() <= adjustment.page_size() {
                panel.show_older();
            }
        }));
        // As the chat grows, its end stays in view if it was, and otherwise what's in view stays.
        adjustment.connect_upper_notify(glib::clone!(#[weak] panel, move |adjustment| {
            if panel.stick.get() {
                panel.scroll_to(adjustment, end(adjustment));
            } else if let Some(from_end) = panel.anchor.take() {
                panel.scroll_to(adjustment, adjustment.upper() - from_end);
            }
        }));
        adjustment.connect_page_size_notify(glib::clone!(#[weak] panel, move |adjustment| {
            if panel.stick.get() {
                panel.scroll_to(adjustment, end(adjustment));
            }
        }));
        adjustment.connect_value_changed(glib::clone!(#[weak] panel, move |adjustment| {
            panel.stick.set(adjustment.value() >= end(adjustment) - 1.0);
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
            if panel.worker.borrow().is_none() {
                panel.models_popup.popup();
            }
        }));
        panel
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.card
    }

    /// Commits any pending toast dismiss callback (such as an un-undone delete) before exit.
    pub fn quitting(&self) {
        self.toast.dismiss();
    }

    /// Shows a generic floating toast at the bottom of the conversation pane.
    pub fn show_toast(&self, message: &str, action: Option<ToastAction>, on_dismiss: Option<Box<dyn FnOnce()>>) {
        self.toast.show(message, action, on_dismiss);
    }

    /// Dismisses any visible toast immediately, running its dismiss callback.
    pub fn dismiss_toast(&self) {
        self.toast.dismiss();
    }

    /// Whether the toast overlay is currently visible.
    pub fn toast_visible(&self) -> bool {
        self.toast.is_visible()
    }

    /// Toggles the pinned state of [session] and persists it across restarts.
    pub fn toggle_pin(self: &Rc<Self>, session: &str) {
        if of_a_task(&self.tasks_listed.borrow(), session) || self.nested_subtasks.borrow().contains(session) {
            return;
        }
        {
            let mut pinned = self.pinned_sessions.borrow_mut();
            if !pinned.remove(session) {
                pinned.insert(session.to_string());
            }
            self.pinned_file.save(&pinned);
        }
        self.show(None);
    }

    /// Removes [session] from the list immediately, stopping any active run and switching to
    /// New conversation if open, with an Undo toast that permanently erases history on dismiss.
    pub fn delete_conversation(self: &Rc<Self>, session: String, title: String) {
        if of_a_task(&self.tasks_listed.borrow(), &session) || self.nested_subtasks.borrow().contains(&session) {
            return;
        }
        self.server.stop(Some(&session));
        let was_open = self.current.borrow().as_deref() == Some(session.as_str());
        if was_open {
            self.viewing.replace(None);
            self.server.new_conversation();
        }
        self.pending_deletes.borrow_mut().insert(session.clone());
        self.show(None);
        let undo_panel = self.clone();
        let undo_session = session.clone();
        let commit_panel = self.clone();
        let commit_session = session;
        self.toast.show(
            &format!("Deleted {title}"),
            Some(ToastAction {
                label: "Undo".into(),
                run: Box::new(move || {
                    undo_panel.pending_deletes.borrow_mut().remove(&undo_session);
                    if was_open && undo_panel.current.borrow().is_none() {
                        undo_panel.server.resume(&undo_session);
                    }
                    undo_panel.show(None);
                }),
            }),
            Some(Box::new(move || {
                commit_panel.pending_deletes.borrow_mut().remove(&commit_session);
                let mut pinned = commit_panel.pinned_sessions.borrow_mut();
                if pinned.remove(&commit_session) {
                    commit_panel.pinned_file.save(&pinned);
                }
                drop(pinned);
                commit_panel.server.delete_conversation(&commit_session);
                commit_panel.show(None);
            })),
        );
    }

    /// Sizes the card for a screen [height] pixels tall: the size it then is, border and all. The
    /// conversation's side takes what the sidebar leaves of it, so nothing inside makes it bigger.
    pub fn fit(&self, height: i32) -> (i32, i32) {
        let sidebar = if self.sidebar.get_visible() { theme::SIDEBAR_WIDTH } else { 0 };
        let size = (theme::RAIL_WIDTH + sidebar + theme::CONVERSATION_WIDTH, theme::PANEL_TALLEST.min(height - 2 * theme::SPACE_M));
        self.card.set_size_request(size.0, size.1);
        size
    }

    /// Readies the card for its window ([windowed]) or for the stage: its look, the Pop out button, and
    /// what Saambha is doing in the header, which the dot shows otherwise.
    pub fn set_windowed(&self, windowed: bool) {
        let (glyph, tip) = if windowed { (icon::POP_IN, POP_IN) } else { (icon::POP_OUT, POP_OUT) };
        self.pop.set_child(Some(&icon::new(glyph)));
        self.pop.set_tooltip_text(Some(tip));
        self.close.set_visible(!windowed);
        self.doing.set_visible(windowed);
        for button in &self.controls {
            button.set_visible(windowed);
        }
        if windowed {
            self.card.remove(&self.header);
            self.handle.set_child(Some(&self.header));
            self.card.prepend(&self.handle);
            self.card.add_css_class("windowed");
            self.card.set_size_request(-1, -1);
        } else {
            self.card.remove_css_class("windowed");
            self.card.remove(&self.handle);
            self.handle.set_child(None::<&gtk::Widget>);
            self.card.prepend(&self.header);
        }
    }

    /// Runs [moved], which moves the card elsewhere, keeping where the chat is scrolled to.
    /// The same part of the conversation stays in view, however its rows rewrap at the new width.
    pub fn keep_scroll(&self, moved: impl FnOnce()) {
        if self.stick.get() {
            moved(); // the end stays in view
            return;
        }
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

    /// Opens the sidebar ([listed]) on its section, or puts it away, and keeps that for next time.
    fn set_listed(&self, listed: bool) {
        let resized = self.sidebar.get_visible() != listed;
        if listed && self.section.get() == Section::Agents {
            self.agents.show();
        }
        self.sidebar.set_visible(listed);
        self.listing.save(&listed);
        self.show_sidebar();
        if resized {
            (self.resized)();
        }
    }

    /// The sidebar's section, and the header's toggle and the rail marked for whether it's open and on what.
    fn show_sidebar(&self) {
        let (listed, shown) = (self.sidebar.get_visible(), self.section.get());
        self.sections.set_visible_child_name(shown.name());
        self.list_button.set_tooltip_text(Some(if listed { "Hide the sidebar" } else { "Show the sidebar" }));
        mark_on(&self.list_button, listed);
        for (button, section) in self.rail.iter().zip(Section::ALL) {
            let active = listed && section == shown;
            mark_on(button, active);
            button.update_state(&[gtk::accessible::State::Pressed(if active { gtk::AccessibleTristate::True } else { gtk::AccessibleTristate::False })]);
        }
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

    /// Applies [status] to the header indicator and pairing bar without refreshing the full view.
    fn apply_status(&self, status: &Activity) {
        self.pairing.set_visible(status.pairing.is_some());
        self.asking.set_label(&status.pairing.as_ref().map(|p| format!("{p} wants to connect")).unwrap_or_default());
        *self.activity.borrow_mut() = status.clone();
        let (state, line) = status.look();
        let running = status.running_count();
        let described = dot::status_line(&line, running);
        let look_changed = self.doing_state.replace((state, running)) != (state, running);
        self.doing.set_tooltip_text(Some(&described));
        self.doing.update_property(&[gtk::accessible::Property::Description(&described)]);
        if look_changed {
            self.doing.queue_draw();
        }
    }

    /// Shows [status] (else keeps what's shown), the conversations, the current one and its title, and
    /// how much of the model's context it leaves. What's gathered from the history shows once it's read.
    pub fn show(self: &Rc<Self>, status: Option<&Activity>) {
        if let Some(status) = status {
            self.apply_status(status);
        }
        let current = self.server.open_conversation();
        self.shows(current.clone());
        // Only update live activity synchronously for the conversation already rendered in [chat];
        // when switching conversations, show_view swaps messages and activity together.
        if self.rendered.borrow().as_ref() == Some(&current) {
            self.show_activity(current.as_deref());
        }
        self.refresh(Panel::show_view);
    }

    /// Applies a live [status] broadcast while the panel is open, skipping the full `server.view()`
    /// refresh when only mid-run tool steps changed.
    pub fn update_status(self: &Rc<Self>, status: &Activity) {
        let prev = self.activity.borrow().clone();
        let prev_current = self.current.borrow().clone();
        self.apply_status(status);
        let current = self.server.open_conversation();
        self.shows(current.clone());
        self.show_activity(current.as_deref());
        if self.refreshes.get() == 0 || needs_view_refresh(&prev, status, prev_current.as_deref(), current.as_deref()) {
            self.refresh(Panel::show_view);
        }
    }

    /// Whether the latest view asked for has arrived and been shown.
    pub fn settled(&self) -> bool {
        self.refreshed.get() == self.refreshes.get()
    }

    /// What goes on in [current]: its steps, and Stop and Pause.
    fn show_activity(&self, current: Option<&str>) {
        let activity = self.activity.borrow().clone();
        // Each conversation is its own: only the one the command runs in shows its steps and Stop.
        let here = current.and_then(|current| activity.work_in(current));
        self.show_working(here);
        let watching: Vec<Watching> = current.map(|c| activity.watching_in(c).into_iter().cloned().collect()).unwrap_or_default();
        self.show_watching(&watching);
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

    /// Opens [name]'s task view (details card and chronological run list), marking runs up to [last] seen.
    fn open_task(self: &Rc<Self>, name: &str, last: Option<f64>) {
        if let Some(last) = last {
            self.seen.borrow_mut().insert(name.to_string(), last);
            self.seen_file.save(&self.seen.borrow());
            self.tasks_listed.borrow_mut().clear(); // to draw it again, without its dot
        }
        self.viewing.replace(Some(name.to_string()));
        self.server.new_conversation();
        self.show(None);
    }

    /// Opens a task run's full conversation so the user can read it and send follow-up messages.
    fn open_run(self: &Rc<Self>, session: &str) {
        self.viewing.replace(None);
        self.server.resume(session);
        self.show(None);
        self.focus();
    }

    fn show_view(self: &Rc<Self>, view: View) {
        let View { current, listings, tasks, conversation, rows, task, task_runs, run_task, context, worker } = view;
        self.shows(current.clone());
        if current.is_some() {
            self.viewing.replace(None); // a conversation opened: leave the task view
        }
        let viewing_task = self.viewing.borrow().clone();
        *self.rendered.borrow_mut() = Some(current.clone());
        self.show_activity(current.as_deref());
        self.show_conversations(&listings, current.as_deref());
        self.show_tasks(tasks, current.as_deref(), viewing_task.as_deref());
        let now = glib::DateTime::now_local().expect("the time now");
        let title = match (&task, &run_task) {
            (Some(task), _) => task_title(&task.name),
            (None, Some(_)) if worker.is_some() => conversation.as_ref().map(chat::title).unwrap_or_default(),
            (None, Some(name)) => match conversation.as_ref().and_then(|c| c.entries.first()).map(|e| e.time) {
                Some(time) => format!("{} · {}", task_title(name), chat::when(time, &now)),
                None => task_title(name),
            },
            (None, None) => conversation.as_ref().map(chat::title).filter(|title| !title.is_empty()).unwrap_or_else(|| "New conversation".into()),
        };
        self.title.set_label(&title);
        self.title.set_tooltip_text(Some(&title));
        *self.current_title.borrow_mut() = title;
        let nested_subtask = current.as_deref().is_some_and(|s| listings.iter().any(|l| l.subtasks.iter().any(|a| a.session == s)));
        let regular = conversation.is_some() && task.is_none() && run_task.is_none() && !nested_subtask;
        self.pin_item.set_visible(regular);
        self.delete_item.set_visible(regular);
        if regular {
            let is_pinned = current.as_deref().is_some_and(|s| self.pinned_sessions.borrow().contains(s));
            set_menu_item_label(&self.pin_item, if is_pinned { "Unpin" } else { "Pin" });
        }
        self.branch.set_visible(conversation.is_some());
        let footer_was_visible = self.footer.get_visible();
        self.footer.set_visible(task.is_none());
        if !footer_was_visible && task.is_none() {
            self.text.grab_focus();
        }
        if let Some(task) = task {
            self.show_task_view(task, task_runs);
        } else {
            self.show_chat(conversation.map(|c| c.entries).unwrap_or_default(), rows, run_task);
        }
        self.shown_context.set(context);
        self.show_context();
        self.worker.replace(worker);
        self.show_running();
    }

    /// How full the shown context is, against the mark.
    fn show_context(&self) {
        let context = self.shown_context.get();
        if let Some(context) = context {
            let fill = chat::fill(context, self.mark.get());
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
    }

    /// The chat shows [current] (None: *New conversation*): the input shows its unsent text and pictures,
    /// keeping those of the one shown until now.
    fn shows(self: &Rc<Self>, current: Option<String>) {
        self.current.replace(current.clone());
        let buffer = self.text.buffer();
        let typed = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
        let left = drafts::Draft { text: typed, pictures: self.attached.borrow().clone() };
        let Some(draft) = self.drafts.borrow_mut().switch(current.as_deref(), left) else { return };
        buffer.set_text(&draft.text);
        self.attached.borrow_mut().clear();
        clear(&self.attachments);
        self.attachments.set_visible(false);
        for path in draft.pictures {
            self.add_picture(path);
        }
    }
    /// Keeps a pasted picture in a file, to send with the command, and shows it above the entry.
    fn attach(self: &Rc<Self>, texture: &gtk::gdk::Texture) {
        let dir = glib::user_data_dir().join("saambha/attachments");
        let path = dir.join(format!("{}.png", glib::real_time()));
        if let Err(e) = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|()| texture.save_to_png(&path).map_err(|e| e.to_string())) {
            log::error!("Can't keep the pasted picture: {e}");
            return;
        }
        self.add_picture(path);
        self.text.grab_focus();
    }

    /// Shows the picture in [path] above the entry, to send with the command.
    fn add_picture(self: &Rc<Self>, path: std::path::PathBuf) {
        let thumbnail = gtk::Picture::for_filename(&path);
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
        self.scroll_to_end();
        glib::spawn_future_local(async move {
            panel.server.send_command(conversation.as_deref(), &text, crate::services::Source::Typed).await;
            panel.show(None);
        });
    }

    /// Lists the tasks: each one's name, when its latest run finished (or that it's running or paused), a dot
    /// if a run finished since it was last opened, and a switch for its timer.
    fn show_tasks(&self, tasks: Vec<TaskListing>, current: Option<&str>, viewing: Option<&str>) {
        let listed: Vec<_> = tasks.into_iter().map(|task| ListedTask::of(task, &self.activity.borrow())).collect();
        let unread = listed.iter().any(|task| task.last.is_some_and(|last| self.unseen(&task.name, last)));
        self.tasks_mark.set_visible(unread);
        let [_, tasks_button, _] = &self.rail;
        tasks_button.set_tooltip_text(Some(if unread { "Tasks: something new" } else { "Tasks" }));
        if unread {
            tasks_button.update_property(&[gtk::accessible::Property::Description("Has unread tasks")]);
        } else {
            tasks_button.reset_property(gtk::AccessibleProperty::Description);
        }
        if *self.tasks_listed.borrow() != listed {
            self.tasks.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for ListedTask { name, running_sessions, last, on, running, mark, description, .. } in &listed {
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
                let unseen = last.is_some_and(|last| self.unseen(name, last));
                if unseen {
                    row.append(&gtk::Label::builder().label("●").css_classes(["unread"]).valign(gtk::Align::Center).tooltip_text("Something new").build());
                }
                if let Some(mark) = self.mark(*mark, running_sessions.clone()) {
                    row.append(&mark);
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
                let row = gtk::ListBoxRow::builder().child(&row).build();
                row.update_property(&[gtk::accessible::Property::Label(name)]);
                self.tasks.append(&row);
            }
            *self.tasks_listed.borrow_mut() = listed;
        }
        let at = viewing
            .and_then(|viewing| self.tasks_listed.borrow().iter().position(|task| task.name == viewing))
            .or_else(|| current.and_then(|current| self.tasks_listed.borrow().iter().position(|task| task.sessions.iter().any(|s| s == current))));
        match at.and_then(|at| self.tasks.row_at_index(at as i32)) {
            Some(row) => self.tasks.select_row(Some(&row)),
            None => self.tasks.unselect_all(),
        }
    }

    /// Whether the task [name] has said something, at [last], since it was last looked at.
    fn unseen(&self, name: &str, last: f64) -> bool {
        self.seen.borrow().get(name).is_none_or(|seen| last > *seen)
    }

    /// Lists [conversations], [current] (a session) selected.
    fn show_conversations(self: &Rc<Self>, conversations: &[Listing], current: Option<&str>) {
        *self.nested_subtasks.borrow_mut() = conversations.iter().flat_map(|l| l.subtasks.iter().map(|a| a.session.clone())).collect();
        let activity = self.activity.borrow();
        let pinned = self.pinned_sessions.borrow();
        let pending = self.pending_deletes.borrow();
        let expanded = self.expanded_conversations.borrow();
        let rows = order_conversations(conversations, &pinned, &pending, &expanded, &activity);
        drop((activity, pinned, pending, expanded));
        if *self.listed.borrow() != rows {
            self.conversations.remove_all();
            let now = glib::DateTime::now_local().expect("the time now");
            for item in &rows {
                match item {
                    SidebarRow::Heading(label) => {
                        let heading = gtk::Label::builder().label(*label).css_classes(["section-label"]).xalign(0.0).build();
                        let row = gtk::ListBoxRow::builder().child(&heading).selectable(false).activatable(false).css_classes(["section-heading"]).build();
                        self.conversations.append(&row);
                    }
                    SidebarRow::Conversation(ListedConversation { session, title, agent, time, mark, pinned, subtask_count, subtasks_running, expanded }) => {
                        let row = gtk::Box::builder().spacing(theme::GAP).build();
                        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                        let named = gtk::Box::builder().spacing(theme::SPACE_XS).build();
                        if let Some(agent) = agent {
                            named.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
                        }
                        named.append(&fitted(gtk::Label::builder().label(title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).hexpand(true).build()));
                        text.append(&named);
                        let meta = gtk::Box::builder().spacing(theme::SPACE_XS).build();
                        meta.append(&gtk::Label::builder().label(chat::when(*time, &now)).css_classes(["when"]).xalign(0.0).hexpand(true).valign(gtk::Align::Center).build());
                        if *subtask_count > 0 {
                            let (toggle, _) = accordion_toggle(*subtask_count, *subtasks_running, *expanded, true, title);
                            let parent_session = session.clone();
                            toggle.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| {
                                {
                                    let mut expanded = panel.expanded_conversations.borrow_mut();
                                    if !expanded.remove(&parent_session) {
                                        expanded.insert(parent_session.clone());
                                    }
                                }
                                panel.show(None);
                            }));
                            meta.append(&toggle);
                        }
                        text.append(&meta);
                        row.append(&text);
                        if *pinned {
                            let pin = icon::new(icon::PIN);
                            pin.add_css_class("pin-mark");
                            pin.set_valign(gtk::Align::Center);
                            row.append(&pin);
                        }
                        if let Some(mark) = self.mark(*mark, vec![session.clone()]) {
                            row.append(&mark);
                        }
                        self.conversations.append(&row);
                    }
                    SidebarRow::Subtask(ListedSubtask { session, agent, title, running, mark }) => {
                        let row = gtk::Box::builder().spacing(theme::GAP).margin_start(theme::NEST).css_classes(["nested"]).build();
                        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).hexpand(true).build();
                        let named = gtk::Box::builder().spacing(theme::SPACE_XS).build();
                        if let Some(agent) = agent {
                            named.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
                        }
                        named.append(&fitted(gtk::Label::builder().label(title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).hexpand(true).build()));
                        text.append(&named);
                        let state = if *running { "Running" } else { "Finished" };
                        text.append(&gtk::Label::builder()
                            .label(state)
                            .css_classes(["task-run-state", if *running { "running" } else { "finished" }])
                            .xalign(0.0)
                            .build());
                        row.append(&text);
                        if let Some(mark) = self.mark(*mark, vec![session.clone()]) {
                            row.append(&mark);
                        }
                        self.conversations.append(&row);
                    }
                }
            }
            *self.listed.borrow_mut() = rows;
        }
        let at = current.and_then(|current| self.listed.borrow().iter().position(|item| match item {
            SidebarRow::Conversation(c) => c.session == current,
            SidebarRow::Subtask(a) => a.session == current,
            SidebarRow::Heading(_) => false,
        }));
        match at.and_then(|at| self.conversations.row_at_index(at as i32)) {
            Some(row) => self.conversations.select_row(Some(&row)),
            None => self.conversations.unselect_all(),
        }
    }

    /// The widget for [mark] on the sidebar entry for [sessions]; watches are stopped from their own rows.
    fn mark(&self, mark: Mark, sessions: Vec<String>) -> Option<gtk::Widget> {
        match mark {
            Mark::Idle => None,
            Mark::Watched => Some(working_or_stop(false).upcast()),
            Mark::Running => Some(self.running_mark(sessions).upcast()),
        }
    }

    /// The mark on a sidebar entry while a run goes on in [sessions]: a working indicator, a stop button under the pointer.
    fn running_mark(&self, sessions: Vec<String>) -> gtk::Button {
        let button = working_or_stop(true);
        let server = self.server.clone();
        button.connect_clicked(move |button| {
            if !sessions.is_empty() {
                for session in &sessions {
                    server.stop(Some(session));
                }
                button.add_css_class("stopping"); // pulses until the run ends and its mark goes
                button.set_sensitive(false);
            }
        });
        button
    }

    /// Lists live activity under the command: tool steps as the agent takes them, plus a working indicator
    /// row for the current task (e.g. "Thinking" or "Compacting") when no tool step is active.
    fn show_working(&self, work: Option<&Work>) {
        let rows = working_rows(work);
        if *self.working_on.borrow() == rows {
            return;
        }
        clear(&self.working);
        for taken in &rows {
            self.working.append(&step(&taken.what, taken.done));
        }
        self.working.set_visible(!rows.is_empty());
        *self.working_on.borrow_mut() = rows;
    }

    /// Lists [watches] running in this conversation, each with a hover-to-stop working indicator; none, and nothing's shown.
    fn show_watching(&self, watches: &[Watching]) {
        if *self.watching_on.borrow() == watches {
            return;
        }
        clear(&self.watching);
        for watch in watches {
            let (server, id) = (self.server.clone(), watch.id);
            self.watching.append(&watch_row(&watch.command, move || server.stop_watch(id)));
        }
        self.watching.set_visible(!watches.is_empty());
        *self.watching_on.borrow_mut() = watches.to_vec();
    }

    /// Shows [task]'s details card and its [runs] in chronological order as clickable links, each with
    /// the subtasks it started nested under it.
    fn show_task_view(self: &Rc<Self>, task: crate::tasks::Task, runs: Vec<TaskRun>) {
        let running_now: Vec<String> = {
            let activity = self.activity.borrow();
            runs.iter().flat_map(|run| std::iter::once(&run.session).chain(run.subtasks.iter().map(|a| &a.session)))
                .filter(|session| activity.running.contains(*session)).cloned().collect()
        };
        let shown = Shown::Task { name: task.name.clone(), about: task.about.clone(), runs: runs.clone(), running: running_now.clone() };
        if self.shown.borrow().as_ref() == Some(&shown) {
            return;
        }
        *self.shown.borrow_mut() = Some(shown);
        *self.older.borrow_mut() = (String::new(), Vec::new());
        clear(&self.chat);
        clear(&self.pinned);
        self.toggle.set_visible(true);
        self.fold(&task.name);

        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XXS).css_classes(["task-about"]).build();
        let run_button = gtk::Button::builder().label("Run now").halign(gtk::Align::Start).margin_top(theme::SPACE_XXS).build();
        let (server, name) = (self.server.clone(), task.name.clone());
        run_button.connect_clicked(move |button| {
            server.run_task_now(&name);
            button.set_label("Started: its run shows below");
            button.set_sensitive(false);
        });
        for (text, class) in [(task.about.description, "title"), (task.about.schedule, "when"), (task.about.command, "details")] {
            if !text.is_empty() {
                card.append(&gtk::Label::builder().label(text).css_classes([class]).xalign(0.0).wrap(true)
                    .wrap_mode(pango::WrapMode::WordChar).selectable(true).build());
            }
        }
        card.append(&run_button);
        self.pinned.append(&card);

        if runs.is_empty() {
            let empty = gtk::Label::builder()
                .label("No runs yet")
                .css_classes(["empty"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .vexpand(true)
                .build();
            self.chat.append(&empty);
        } else {
            let now = glib::DateTime::now_local().expect("the time now");
            for run in runs {
                let running = running_now.contains(&run.session);
                let when = if run.time > 0.0 { chat::when(run.time, &now) } else { String::new() };
                let state = if running { "Running" } else { "Finished" };
                let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(theme::SPACE_XS).hexpand(true).build();
                let header = gtk::Box::builder().spacing(theme::GAP).hexpand(true).build();
                if !when.is_empty() {
                    header.append(&gtk::Label::builder().label(&when).css_classes(["when"]).xalign(0.0).build());
                }
                header.append(&gtk::Label::builder()
                    .label(state)
                    .css_classes(["task-run-state", if running { "running" } else { "finished" }])
                    .hexpand(true)
                    .xalign(1.0)
                    .build());
                content.append(&header);
                if !run.preview.is_empty() {
                    content.append(&fitted(gtk::Label::builder()
                        .label(&run.preview)
                        .css_classes(["task-run-preview"])
                        .xalign(0.0)
                        .ellipsize(pango::EllipsizeMode::End)
                        .build()));
                }
                let button = gtk::Button::builder().child(&content).css_classes(["task-run"]).hexpand(true).build();
                let accessible = match (when.is_empty(), run.preview.is_empty()) {
                    (false, false) => format!("{when} · {state} · {}", run.preview),
                    (false, true) => format!("{when} · {state}"),
                    (true, false) => format!("{state} · {}", run.preview),
                    (true, true) => state.to_string(),
                };
                button.update_property(&[gtk::accessible::Property::Label(&accessible)]);
                let session = run.session.clone();
                button.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| panel.open_run(&session)));
                self.chat.append(&button);
                if !run.subtasks.is_empty() {
                    let expanded = self.expanded_task_runs.borrow().contains(&run.session);
                    let any_running = run.subtasks.iter().any(|a| running_now.contains(&a.session));
                    let (toggle, chevron) = accordion_toggle(run.subtasks.len(), any_running, expanded, false, &accessible);
                    toggle.set_margin_start(theme::NEST);
                    toggle.set_halign(gtk::Align::Start);
                    let subtasks_box = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(theme::SPACE_XS)
                        .visible(expanded)
                        .build();
                    for started in &run.subtasks {
                        subtasks_box.append(&self.subtask_run(started, running_now.contains(&started.session)));
                    }
                    let run_session = run.session.clone();
                    toggle.connect_clicked(glib::clone!(
                        #[weak(rename_to = panel)] self,
                        #[weak] subtasks_box,
                        #[weak] chevron,
                        move |button| {
                            let now_expanded = {
                                let mut expanded = panel.expanded_task_runs.borrow_mut();
                                if expanded.remove(&run_session) { false } else { expanded.insert(run_session.clone()); true }
                            };
                            subtasks_box.set_visible(now_expanded);
                            chevron.set_label(if now_expanded { "▾" } else { "▸" });
                            button.update_state(&[gtk::accessible::State::Expanded(Some(now_expanded))]);
                        }
                    ));
                    self.chat.append(&toggle);
                    self.chat.append(&subtasks_box);
                }
            }
        }
        self.scroll_to_end();
    }

    /// The link, nested under its run, to the subtask [started], [running] or finished.
    fn subtask_run(self: &Rc<Self>, started: &SubtaskRun, running: bool) -> gtk::Button {
        let state = if running { "Running" } else { "Finished" };
        let content = gtk::Box::builder().spacing(theme::SPACE_XS).hexpand(true).build();
        if let Some(agent) = &started.agent {
            content.append(&gtk::Label::builder().label(agent).css_classes(["agent"]).build());
        }
        content.append(&fitted(gtk::Label::builder().label(&started.title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).hexpand(true).build()));
        content.append(&gtk::Label::builder().label(state).css_classes(["task-run-state", if running { "running" } else { "finished" }]).build());
        let button = gtk::Button::builder().child(&content).css_classes(["task-run", "task-subtask"]).margin_start(theme::NEST).hexpand(true).build();
        button.update_property(&[gtk::accessible::Property::Label(&subtask_run_label(started, state))]);
        let session = started.session.clone();
        button.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| panel.open_run(&session)));
        button
    }

    /// Shows [entries] (as [rows]), with a back link to [run_task] if it's a scheduled task's run conversation.
    fn show_chat(self: &Rc<Self>, entries: Vec<Entry>, mut rows: Vec<Row>, run_task: Option<String>) {
        let shown = Shown::Conversation { entries, run_task: run_task.clone() };
        if self.shown.borrow().as_ref() == Some(&shown) {
            return;
        }
        let (next, session) = match &shown {
            Shown::Conversation { entries, .. } => (
                entries.last().map(|entry| entry.next.clone()).unwrap_or_default(),
                entries.first().map(|entry| entry.session.clone()).unwrap_or_default(),
            ),
            Shown::Task { .. } => unreachable!(),
        };
        self.placeholder.set_label(&if next.is_empty() { PLACEHOLDER.to_string() } else { next.clone() });
        *self.next.borrow_mut() = next;
        let same = self.shown.borrow().as_ref().is_some_and(|prev| match prev {
            Shown::Conversation { entries, run_task: prev_task } => {
                !session.is_empty()
                    && entries.first().is_some_and(|entry| entry.session == session)
                    && prev_task == &run_task
            }
            Shown::Task { .. } => false,
        });
        let prior = self.shown_rows.borrow().clone();
        if same && rows.len() >= prior.len() && rows[..prior.len()] == prior[..] {
            *self.shown.borrow_mut() = Some(shown);
            let mut after = self.working.prev_sibling();
            for row in rows[prior.len()..].iter().cloned() {
                if let Some(widget) = self.row(row, &session) {
                    self.chat.insert_child_after(&widget, after.as_ref());
                    after = Some(widget);
                }
            }
            *self.shown_rows.borrow_mut() = rows;
            return;
        }
        *self.shown.borrow_mut() = Some(shown);
        *self.shown_rows.borrow_mut() = rows.clone();
        let latest = rows.split_off(rows.len().saturating_sub(CHAT_BATCH));
        clear(&self.chat);
        clear(&self.pinned);
        self.toggle.set_visible(false);
        if let Some(name) = run_task {
            let back = gtk::Button::builder()
                .label(format!("← {}", task_title(&name)))
                .css_classes(["task-back"])
                .halign(gtk::Align::Start)
                .build();
            back.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, move |_| {
                let last = panel.tasks_listed.borrow().iter().find(|t| t.name == name).and_then(|t| t.last);
                panel.open_task(&name, last);
            }));
            self.pinned.append(&back);
            self.pinned.set_visible(true);
        } else {
            self.pinned.set_visible(false);
        }
        if latest.is_empty() {
            let empty = gtk::Label::builder()
                .label("Your commands and Saambha's replies show up here")
                .css_classes(["empty"])
                .wrap(true)
                .justify(gtk::Justification::Center)
                .vexpand(true)
                .build();
            self.chat.append(&empty);
        }
        for row in latest {
            if let Some(widget) = self.row(row, &session) {
                self.chat.append(&widget);
            }
        }
        self.chat.append(&self.working);
        self.chat.append(&self.watching);
        *self.older.borrow_mut() = (session, rows);
        // the rows before, till they fill the chat
        let (width, height) = (self.scroller.width().min(theme::CONVERSATION_WIDEST), self.scroller.height());
        if width > 0 && height > 0 {
            while self.chat.measure(gtk::Orientation::Vertical, width).1 <= height && self.build_older() {}
        }
        self.scroll_to_end();
    }

    /// Builds the rows before those the chat shows, a batch of them, keeping what's in view where it is.
    /// Deferred off layout signals so GTK doesn't drop the resize queued inside size_allocate.
    fn show_older(self: &Rc<Self>) {
        if self.older.borrow().1.is_empty() || self.loading.replace(true) {
            return;
        }
        let panel = self.clone();
        glib::idle_add_local_once(move || {
            panel.loading.set(false);
            let adjustment = panel.scroller.vadjustment();
            let from_end = adjustment.upper() - adjustment.value();
            if !panel.build_older() {
                return;
            }
            if !panel.stick.get() {
                panel.anchor.set(Some(from_end));
            }
        });
    }

    /// Builds the rows before those the chat shows, a batch of them; none left, and it says so.
    fn build_older(&self) -> bool {
        let (session, batch) = {
            let mut older = self.older.borrow_mut();
            let at = older.1.len().saturating_sub(CHAT_BATCH);
            (older.0.clone(), older.1.split_off(at))
        };
        let built = !batch.is_empty();
        let mut after: Option<gtk::Widget> = None;
        for row in batch {
            if let Some(widget) = self.row(row, &session) {
                self.chat.insert_child_after(&widget, after.as_ref());
                after = Some(widget);
            }
        }
        built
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
                crate::ui::blocks::widget(&component, &self.actions(session, time))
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
        let (server, shown, shown_rows, stick, session) =
            (self.server.clone(), self.shown.clone(), self.shown_rows.clone(), self.stick.clone(), session.to_string());
        let changed = Rc::new(move |details: String| {
            if let Some(Shown::Conversation { entries, .. }) = shown.borrow_mut().as_mut() {
                for entry in entries.iter_mut().filter(|entry| entry.time == time) {
                    entry.details = details.clone();
                }
            }
            for row in shown_rows.borrow_mut().iter_mut() {
                if let Row::Details(text, at) = row && *at == time {
                    *text = details.clone();
                }
            }
        });
        let (done, choose) = ((server.clone(), session.clone(), changed.clone()), (server, session, changed, stick));
        Rc::new(crate::ui::blocks::Actions {
            done: Box::new(move |path, ticked| {
                let (server, session, changed) = &done;
                if let Some(details) = server.set_done(session, time, path, ticked) {
                    changed(details);
                }
            }),
            choose: Box::new(move |path, chosen| {
                let (server, session, changed, stick) = &choose;
                let Some((details, answer)) = server.choose(session, time, path, chosen) else { return };
                changed(details);
                stick.set(true);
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

    /// Names the harness, model and effort the next command runs with on the button, which offers
    /// them to switch unless an agent's task is shown: that runs as its AGENT.md says.
    fn show_running(&self) {
        let ((harness, _), model, (effort, _)) = (self.server.harness(), self.server.model(), self.server.effort());
        let (label, tip) = running(self.worker.borrow().as_ref(), &harness, &model, &effort);
        self.model_name.set_label(&label);
        self.model.set_tooltip_text(Some(&tip));
        let switchable = self.switchable.get() && self.worker.borrow().is_none();
        self.model_arrow.set_visible(switchable);
        self.model.set_sensitive(switchable);
        if !switchable {
            self.models_popup.popdown();
        }
    }

    /// Offers the harnesses and [models] (the current harness's) to switch to, and a slider for its
    /// efforts, each under its heading; with nothing to switch, the harness and model are only named.
    /// The popup stays open on a switch, so several can be made in a row.
    fn show_choices(self: &Rc<Self>, models: Vec<String>) {
        let ((harness, harnesses), model, (effort, efforts)) = (self.server.harness(), self.server.model(), self.server.effort());
        self.switchable.set(harnesses.len() > 1 || !models.is_empty() || efforts.len() > 1);
        self.show_running();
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

    /// Sets [adjustment] to [value] and re-queues the viewport's allocation off layout signals:
    /// calling `set_value` inside `GtkViewport::size_allocate` drops the viewport's `queue_allocate`,
    /// leaving the rendered scroll offset behind the adjustment's value.
    fn scroll_to(&self, adjustment: &gtk::Adjustment, value: f64) {
        adjustment.set_value(value);
        if let Some(viewport) = self.scroller.child() {
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, glib::clone!(#[weak] viewport, #[upgrade_or] glib::ControlFlow::Break, move || {
                viewport.queue_allocate();
                glib::ControlFlow::Break
            }));
        }
    }

    /// Scrolls to the end and sticks there as the chat grows.
    fn scroll_to_end(&self) {
        self.anchor.set(None);
        self.stick.set(true);
        let adjustment = self.scroller.vadjustment();
        adjustment.set_value(end(&adjustment));
    }
}

/// The scroll position at the end of [adjustment].
fn end(adjustment: &gtk::Adjustment) -> f64 {
    (adjustment.upper() - adjustment.page_size()).max(0.0)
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

/// The footer's label and tooltip for what the next command runs with: [worker]'s harness and model on
/// its task (its name, once its AGENT.md is gone), else main Saambha's [harness], [model] and [effort].
fn running(worker: Option<&Worker>, harness: &str, model: &str, effort: &str) -> (String, String) {
    match worker {
        Some(Worker { runs: Some((harness, model)), agent }) => (format!("{harness} · {model}"), format!("{agent} runs {harness}, {model}")),
        Some(Worker { agent, runs: None }) => (agent.clone(), format!("{agent}: its AGENT.md is missing")),
        None => (format!("{harness} · {model}"), format!("{harness}, {model}, {effort} effort")),
    }
}

/// What a screen reader says of the link to the subtask [started], in [state].
fn subtask_run_label(started: &SubtaskRun, state: &str) -> String {
    let whose = started.agent.as_ref().map_or("Subtask".to_string(), |agent| format!("{agent}'s task"));
    match started.title.as_str() {
        "" => format!("{whose} · {state}"),
        title => format!("{whose}: {title} · {state}"),
    }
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

/// Accessible label for an accordion toggle controlling [count] nested subtask conversations.
fn accordion_accessible_label(count: usize, running: bool) -> String {
    let noun = if count == 1 { "subtask" } else { "subtasks" };
    if running { format!("{count} {noun} · Running") } else { format!("{count} {noun}") }
}

/// A compact disclosure toggle button for nested subtask conversations, returning the button and its chevron label.
fn accordion_toggle(count: usize, running: bool, expanded: bool, compact: bool, parent_label: &str) -> (gtk::Button, gtk::Label) {
    let chevron = gtk::Label::new(Some(if expanded { "▾" } else { "▸" }));
    let text = if compact {
        count.to_string()
    } else {
        format!("{count} {}", if count == 1 { "subtask" } else { "subtasks" })
    };
    let content = gtk::Box::builder().spacing(theme::SPACE_XS).build();
    content.append(&chevron);
    content.append(&gtk::Label::new(Some(&text)));
    if running {
        content.append(&gtk::Label::builder().label("●").css_classes(["accordion-running"]).build());
    }
    let button = gtk::Button::builder().child(&content).css_classes(["accordion-toggle"]).build();
    let label = accordion_accessible_label(count, running);
    button.update_property(&[
        gtk::accessible::Property::Label(&label),
        gtk::accessible::Property::Description(parent_label),
    ]);
    button.update_state(&[gtk::accessible::State::Expanded(Some(expanded))]);
    (button, chevron)
}

/// Builds the sidebar's Conversations rows: pinned conversations newest-first under "Pinned",
/// followed by unpinned conversations under "Recent" when any are pinned, hiding pending deletes
/// and expanding nested subtask conversations only for parents in [expanded].
fn order_conversations(
    conversations: &[Listing],
    pinned: &HashSet<String>,
    pending_deletes: &HashSet<String>,
    expanded: &HashSet<String>,
    activity: &Activity,
) -> Vec<SidebarRow> {
    let mut pinned_items = Vec::new();
    let mut recent_items = Vec::new();
    for l in conversations {
        if pending_deletes.contains(&l.session) {
            continue;
        }
        let is_pinned = pinned.contains(&l.session);
        let is_expanded = !l.subtasks.is_empty() && expanded.contains(&l.session);
        let subtasks_running = l.subtasks.iter().any(|a| activity.running.contains(&a.session));
        let target = if is_pinned { &mut pinned_items } else { &mut recent_items };
        target.push(SidebarRow::Conversation(ListedConversation {
            session: l.session.clone(),
            title: l.title.clone(),
            agent: l.agent.clone(),
            time: l.time,
            mark: Mark::of(activity, Some(&l.session), activity.running.contains(&l.session)),
            pinned: is_pinned,
            subtask_count: l.subtasks.len(),
            subtasks_running,
            expanded: is_expanded,
        }));
        if is_expanded {
            for a in &l.subtasks {
                let running = activity.running.contains(&a.session);
                target.push(SidebarRow::Subtask(ListedSubtask {
                    session: a.session.clone(),
                    agent: a.agent.clone(),
                    title: a.title.clone(),
                    running,
                    mark: Mark::of(activity, Some(&a.session), running),
                }));
            }
        }
    }
    let mut rows = Vec::new();
    if !pinned_items.is_empty() {
        rows.push(SidebarRow::Heading("Pinned"));
        rows.extend(pinned_items);
        if !recent_items.is_empty() {
            rows.push(SidebarRow::Heading("Recent"));
            rows.extend(recent_items);
        }
    } else {
        rows.extend(recent_items);
    }
    rows
}

/// The live activity rows shown below the messages for a running conversation.
fn working_rows(work: Option<&Work>) -> Vec<Step> {
    let Some(work) = work else { return Vec::new() };
    let mut rows = work.steps.clone();
    if !rows.iter().any(|s| !s.done) {
        let label = if rows.is_empty() && !work.task.is_empty() {
            work.task.clone()
        } else {
            "Thinking".to_string()
        };
        rows.push(Step { what: label, done: false });
    }
    rows
}

/// Marks [button] as on, or not.
fn mark_on(button: &gtk::Button, on: bool) {
    if on { button.add_css_class("on") } else { button.remove_css_class("on") }
}

/// Whether a live status change can have altered what `server.view()` gathers (history, sidebar
/// listings, tasks, context or worker). Mid-run tool-step updates on already-working conversations
/// don't change any of those; `show_activity` updates the open chat's steps directly.
fn needs_view_refresh(prev: &Activity, next: &Activity, prev_current: Option<&str>, current: Option<&str>) -> bool {
    if prev_current != current
        || prev.running != next.running
        || prev.watching != next.watching
        || prev.titled != next.titled
    {
        return true;
    }
    prev.working.len() != next.working.len()
        || prev.working.iter().zip(&next.working).any(|(a, b)| a.conversation != b.conversation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_footer_names_an_agents_harness_and_model_on_its_task_and_main_saambhas_elsewhere() {
        let worker = |runs: Option<(&str, &str)>| Worker { agent: "saambha-code".into(), runs: runs.map(|(h, m)| (h.into(), m.into())) };
        assert_eq!(running(None, "claude", "opus", "high"), ("claude · opus".into(), "claude, opus, high effort".into()));
        assert_eq!(running(Some(&worker(Some(("agy", "gemini")))), "claude", "opus", "high"), ("agy · gemini".into(), "saambha-code runs agy, gemini".into()));
        assert_eq!(running(Some(&worker(None)), "claude", "opus", "high").0, "saambha-code");
    }

    fn news(subtasks: &[&str]) -> TaskListing {
        let task = crate::tasks::Task { name: "news".into(), on: Some(true), runs: vec!["news-1".into()], running: false, about: Default::default() };
        TaskListing { task, last: Some(1.0), subtasks: subtasks.iter().map(|a| (*a).into()).collect() }
    }

    // TASK-4
    #[test]
    fn a_task_runs_while_a_subtask_its_run_started_does() {
        let activity = Activity { running: vec!["apply".into()], ..Activity::default() };

        let listed = ListedTask::of(news(&["apply"]), &activity);
        let idle = ListedTask::of(news(&[]), &activity);

        assert_eq!((listed.running, listed.mark, listed.running_sessions), (true, Mark::Running, vec!["apply".to_string()]));
        assert_eq!((idle.running, idle.mark), (false, Mark::Idle));
    }

    // TASK-5
    #[test]
    fn a_subtask_a_run_started_is_neither_pinned_nor_deleted() {
        let tasks = [ListedTask::of(news(&["apply"]), &Activity::default())];

        assert!(of_a_task(&tasks, "news-1"));
        assert!(of_a_task(&tasks, "apply"));
        assert!(!of_a_task(&tasks, "chat"));
    }

    // TASK-5
    #[test]
    fn a_subtask_under_a_run_is_named_by_its_agent_if_any_title_and_state() {
        let started = SubtaskRun { session: "apply".into(), agent: Some("saambha-code".into()), title: "Apply to Acme".into(), time: 1.0 };
        assert_eq!(subtask_run_label(&started, "Running"), "saambha-code's task: Apply to Acme · Running");
        assert_eq!(subtask_run_label(&SubtaskRun { title: String::new(), ..started.clone() }, "Finished"), "saambha-code's task · Finished");
        assert_eq!(subtask_run_label(&SubtaskRun { agent: None, ..started }, "Finished"), "Subtask: Apply to Acme · Finished");
    }

    fn watching(conversation: &str) -> Activity {
        Activity { watching: vec![Watching { id: 1, conversation: conversation.into(), command: "make".into() }], ..Activity::default() }
    }

    #[test]
    fn mark_is_a_plain_working_indicator_while_only_a_watch_runs() {
        assert_eq!(Mark::of(&watching("a"), Some("a"), false), Mark::Watched);
    }

    #[test]
    fn mark_stops_the_run_while_one_goes_on_even_with_a_watch() {
        assert_eq!(Mark::of(&watching("a"), Some("a"), true), Mark::Running);
        assert_eq!(Mark::of(&Activity::default(), Some("a"), true), Mark::Running);
    }

    #[test]
    fn mark_ignores_watches_in_other_conversations() {
        assert_eq!(Mark::of(&watching("b"), Some("a"), false), Mark::Idle);
        assert_eq!(Mark::of(&watching("b"), None, false), Mark::Idle);
    }

    #[test]
    fn working_rows_shows_task_indicator_when_no_steps_yet() {
        let work = Work { conversation: "c1".into(), task: "Thinking".into(), steps: Vec::new() };
        assert_eq!(working_rows(Some(&work)), vec![Step { what: "Thinking".into(), done: false }]);

        let compacting = Work { conversation: "c1".into(), task: "Compacting".into(), steps: Vec::new() };
        assert_eq!(working_rows(Some(&compacting)), vec![Step { what: "Compacting".into(), done: false }]);
    }

    #[test]
    fn working_rows_does_not_duplicate_indicator_while_a_tool_step_runs() {
        let steps = vec![
            Step { what: "skill spotify".into(), done: true },
            Step { what: "bash: playerctl play".into(), done: false },
        ];
        let work = Work { conversation: "c1".into(), task: "Running bash: playerctl play".into(), steps: steps.clone() };
        assert_eq!(working_rows(Some(&work)), steps);
    }

    #[test]
    fn working_rows_appends_thinking_indicator_once_all_steps_finish() {
        let steps = vec![Step { what: "skill spotify".into(), done: true }];
        let work = Work { conversation: "c1".into(), task: "Running skill spotify".into(), steps };
        assert_eq!(working_rows(Some(&work)), vec![
            Step { what: "skill spotify".into(), done: true },
            Step { what: "Thinking".into(), done: false },
        ]);
    }

    #[test]
    fn working_rows_is_empty_when_not_working() {
        assert!(working_rows(None).is_empty());
    }

    fn listing(session: &str, time: f64, subtasks: Vec<SubtaskRun>) -> Listing {
        Listing { session: session.into(), title: session.into(), time, agent: None, subtasks }
    }

    #[test]
    fn order_conversations_groups_pinned_above_recent_and_hides_pending_deletes() {
        let listings = vec![listing("c3", 30.0, vec![]), listing("c2", 20.0, vec![]), listing("c1", 10.0, vec![])];
        let empty = HashSet::new();
        let activity = Activity::default();

        // Without pins, no section headings are inserted.
        let flat = order_conversations(&listings, &empty, &empty, &empty, &activity);
        let flat_sessions: Vec<_> = flat.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => c.session.clone(),
            SidebarRow::Subtask(a) => format!(">{}", a.session),
        }).collect();
        assert_eq!(flat_sessions, ["c3", "c2", "c1"]);

        // Pinning c1 and c3 puts them newest-first under Pinned, with c2 under Recent.
        let pinned: HashSet<String> = ["c1".into(), "c3".into()].into();
        let grouped = order_conversations(&listings, &pinned, &empty, &empty, &activity);
        let grouped_rows: Vec<_> = grouped.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => format!("{}:{}", c.session, c.pinned),
            SidebarRow::Subtask(a) => format!(">{}", a.session),
        }).collect();
        assert_eq!(grouped_rows, ["#Pinned", "c3:true", "c1:true", "#Recent", "c2:false"]);

        // Pending deletes are hidden; if all unpinned are hidden, Recent heading is omitted.
        let pending: HashSet<String> = ["c2".into()].into();
        let hidden = order_conversations(&listings, &pinned, &pending, &empty, &activity);
        let hidden_rows: Vec<_> = hidden.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => c.session.clone(),
            SidebarRow::Subtask(a) => format!(">{}", a.session),
        }).collect();
        assert_eq!(hidden_rows, ["#Pinned", "c3", "c1"]);
    }

    // CHAT-19
    #[test]
    fn order_conversations_collapses_nested_subtasks_by_default_and_expands_on_toggle() {
        let subtasks = vec![
            SubtaskRun { session: "a1".into(), agent: Some("saambha-code".into()), title: "Fix".into(), time: 11.0 },
            SubtaskRun { session: "a2".into(), agent: None, title: "Look up".into(), time: 12.0 },
        ];
        let listings = vec![listing("c2", 20.0, vec![]), listing("c1", 10.0, subtasks)];
        let empty = HashSet::new();
        let activity = Activity { running: vec!["a2".into()], ..Activity::default() };

        // Collapsed by default: nested subtasks are hidden, parent carries count and running flag.
        let collapsed = order_conversations(&listings, &empty, &empty, &empty, &activity);
        assert_eq!(collapsed.len(), 2);
        let SidebarRow::Conversation(parent) = &collapsed[1] else { panic!("expected parent row") };
        assert_eq!((parent.subtask_count, parent.subtasks_running, parent.expanded), (2, true, false));

        // Expanded: nested subtasks appear right under their parent in chronological order.
        let expanded: HashSet<String> = ["c1".into()].into();
        let open = order_conversations(&listings, &empty, &empty, &expanded, &activity);
        let summary: Vec<String> = open.iter().map(|r| match r {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => format!("{}:{}({})", c.session, c.subtask_count, c.expanded),
            SidebarRow::Subtask(a) => format!(">{}:{}:{}", a.session, a.agent.as_deref().unwrap_or("-"), a.running),
        }).collect();
        assert_eq!(summary, ["c2:0(false)", "c1:2(true)", ">a1:saambha-code:false", ">a2:-:true"]);
    }

    #[test]
    fn needs_view_refresh_skips_mid_run_tool_step_updates() {
        let step = |what: &str, done: bool| crate::status::Step { what: what.into(), done };
        let work = |conversation: &str, task: &str, steps: Vec<crate::status::Step>| Work {
            conversation: conversation.into(),
            task: task.into(),
            steps,
        };
        let base = Activity {
            running: vec!["c1".into(), "bg".into()],
            working: vec![
                work("c1", "Thinking", vec![step("bash: ls", false)]),
                work("bg", "Thinking", vec![step("read: a.rs", false)]),
            ],
            ..Activity::default()
        };

        // Tool step added in a background conversation: skip full view refresh.
        let mut bg_step = base.clone();
        bg_step.working[1].steps = vec![step("read: a.rs", true), step("bash: cargo test", false)];
        assert!(!needs_view_refresh(&base, &bg_step, Some("c1"), Some("c1")));

        // Tool step or task label updated in the open conversation: show_activity handles it directly.
        let mut cur_step = base.clone();
        cur_step.working[0].task = "Running bash".into();
        cur_step.working[0].steps.push(step("read: b.rs", false));
        assert!(!needs_view_refresh(&base, &cur_step, Some("c1"), Some("c1")));

        // Speaking / listening / pairing changes don't alter history or sidebar listings.
        let mut speaking = base.clone();
        speaking.speaking = true;
        assert!(!needs_view_refresh(&base, &speaking, Some("c1"), Some("c1")));

        // Run ends or starts: history and sidebar marks change, so refresh.
        let mut ended = base.clone();
        ended.running = vec!["c1".into()];
        assert!(needs_view_refresh(&base, &ended, Some("c1"), Some("c1")));

        // A conversation leaves working: refresh.
        let mut left_working = base.clone();
        left_working.working.pop();
        assert!(needs_view_refresh(&base, &left_working, Some("c1"), Some("c1")));

        // A watch starts: refresh.
        let mut watched = base.clone();
        watched.watching.push(Watching { id: 1, conversation: "c1".into(), command: "gh pr checks".into() });
        assert!(needs_view_refresh(&base, &watched, Some("c1"), Some("c1")));

        // A title arrives: refresh.
        let mut titled = base.clone();
        titled.titled = 1;
        assert!(needs_view_refresh(&base, &titled, Some("c1"), Some("c1")));

        // Open conversation switches: refresh.
        assert!(needs_view_refresh(&base, &base, Some("c1"), Some("bg")));
    }
}

