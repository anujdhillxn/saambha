//! The chat panel's card: the conversations on the left (unless put away), and beside them what Saambha
//! is doing, the current conversation, a box to type a command in with how much of the model's context
//! it fills and the harness and model under it, and what else can be done about it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;

use crate::status::{Activity, Watching};
use crate::ui::chat;
use crate::ui::hosts::{Host, Hosts};
use crate::ui::icon;
use crate::ui::saved::Saved;
use crate::ui::server::{Server, once};
use crate::listings::{NEW_CONVERSATION, TaskRun, task_title};
use crate::ui::view::{Opening, View};
use crate::artifact_chats::Viewed;
use crate::ui::theme;
use settings::SettingsSection;
use chat_view::{ChatView, rows};
use message_bar::{Act, Kind, Message, MessageBar};
use super::component::{Component, Mounted, Place, Scope};
use sidebar::{Section, mark_on, mark_pressed};
pub use toast::{Toast, ToastAction};

mod activity;
mod artifact_list;
mod artifact_view;
mod artifacts;
mod build;
mod chat_view;
mod composer;
mod conversations;
mod drafts;
mod faded;
mod faded_label;
mod finder;
mod header;
mod host_switcher;
mod listing;
mod live;
mod message_bar;
mod reveal;
mod settings;
mod show_more;
mod side_chat;
mod sidebar;
mod task_list;
mod tasks;
mod toast;
mod widgets;
mod window;

/// What the chat pane currently shows: either a conversation or a task's run list.
#[derive(PartialEq)]
enum Shown {
    Conversation {
        session: String,
        run_task: Option<String>,
    },
    Task {
        name: String,
        about: crate::tasks::About,
        runs: Vec<TaskRun>,
        /// Those of its runs and their agents' tasks running now.
        running: Vec<String>,
    },
}

/// The most frames [Panel::keep_scroll] waits for the chat to settle at its new width.
const KEEP_SCROLL_FRAMES: u32 = 30;
/// The chat's rows built at a time: the latest when a conversation opens, the ones before as it's
/// scrolled up to (or while what's shown doesn't fill the chat), so a long conversation opens as
/// quickly as a short one. Enough to fill the card, unless all are one line, and not many more: GTK lays
/// out every row built, in view or not, and a long reply takes tens of milliseconds.
const CHAT_BATCH: usize = 12;

#[derive(Default)]
pub struct PanelState {
    section: std::cell::Cell<Section>,
    settings_page: std::cell::Cell<i32>,
    viewing: RefCell<Option<String>>,
    artifact: RefCell<Option<Opening>>,
    drafts: RefCell<drafts::Drafts>,
    attached: RefCell<Vec<std::path::PathBuf>>,
    buffer: gtk::TextBuffer,
}

impl PanelState {
    /// The artifact open, if [conversation] is the one shown beside it: what's sent there is about it.
    fn beside(&self, conversation: Option<&str>) -> Option<Viewed> {
        self.artifact.borrow().as_ref().filter(|open| Some(open.conversation.as_str()) == conversation)
            .map(|open| Viewed { slug: open.slug.clone(), version: open.version })
    }

    /// Leaves what's open of the host shown till now, for another's to be: what's typed for its conversations is kept.
    pub(super) fn leave_host(&self) {
        self.viewing.take();
        self.artifact.take();
        self.settings_page.take();
        if self.section.get() == Section::Settings { self.section.take(); }
    }
}

/// What the panel asks of what it's in.
pub struct Asks {
    /// To put it away.
    pub close: Box<dyn Fn()>,
    /// To move it into its window or back.
    pub pop: Box<dyn Fn()>,
    /// To open the detailed logs.
    pub logs: Box<dyn Fn()>,
    /// To place it again, as its size has changed.
    pub resized: Box<dyn Fn()>,
    /// To show another host.
    pub switch: Box<dyn Fn(Host)>,
}

pub struct Panel {
    server: Server,
    hosts: Rc<Hosts>,
    card: gtk::Box,
    sidebar: gtk::Box,
    /// The sidebar's sections, one shown at a time; the rail's buttons for them, in [Section::ALL]'s
    /// order; and the one shown, or last shown while the sidebar is put away.
    sections: gtk::Stack,
    rail: [gtk::Button; 4],
    /// The conversation, with the artifact open, or the Settings page picked, while the sidebar's on Settings.
    views: gtk::Stack,
    state: Rc<PanelState>,
    composer: Mounted<Rc<composer::Composer>>,
    conversations: Mounted<Rc<conversations::Conversations>>,
    tasks: Mounted<Rc<task_list::Tasks>>,
    artifacts: Mounted<Rc<artifact_list::Artifacts>>,
    /// The artifact open, in its pane.
    artifact: RefCell<Option<Mounted<Rc<artifact_view::ArtifactView>>>>,
    artifact_pane: gtk::Overlay,
    /// Beside it, or in its place while none is open, the conversation: holds [Self::main].
    side: gtk::Overlay,
    main: gtk::Box,
    /// Above the conversation beside an artifact, to switch to another of its conversations.
    switcher: Mounted<Rc<side_chat::Switcher>>,
    /// Whether the chat beside an artifact is open, kept for next time.
    side_chat: Saved<bool>,
    /// Whether the chat is open, which an artifact's data comes only while it is.
    open: Rc<std::cell::Cell<bool>>,
    header: Mounted<header::Bar>,
    /// Whether the sidebar is open, kept for next time.
    listing: Saved<bool>,
    resized: Box<dyn Fn()>,
    content: Place<Rc<ChatView>>,
    /// What's going on, as last told: its steps show only in the conversation they're in.
    activity: RefCell<Activity>,
    scroller: gtk::ScrolledWindow,
    /// Holds [Self::scroller].
    pane: gtk::Overlay,
    message_bar: Rc<MessageBar>,
    /// Generic floating toast overlay at the bottom of the conversation's pane, or the artifact's.
    toast: Rc<Toast>,
    /// Task run sessions whose nested agents accordion is expanded in the task view.
    expanded_task_runs: RefCell<HashSet<String>>,
    /// How many of its runs were asked for in the task view, 0 till more than fit were.
    runs_loaded: Rc<std::cell::Cell<usize>>,
    /// How many of its subtasks were asked for under each task run, if more than show at first were.
    run_subtasks_loaded: RefCell<HashMap<String, usize>>,
    /// Above the chat, not scrolled with it: a task's details card, or a back link on a task run.
    pinned: gtk::Box,
    /// The tasks whose card is folded away, kept across restarts.
    collapsed: Saved<std::collections::HashSet<String>>,
    shown: RefCell<Option<Shown>>,
    /// The conversation whose messages are rendered in [chat] (None before the first view).
    rendered: RefCell<Option<Option<String>>>,
    /// The latest of the views asked for: only it is shown, however they come back.
    refreshes: std::cell::Cell<u64>,
    /// The latest refresh shown.
    refreshed: std::cell::Cell<u64>,
}

impl Panel {
    /// Has what runs only while the chat is open stop, as it closes (ART-11).
    pub fn closed(&self) {
        self.open.set(false);
        if let Some(artifact) = self.artifact.borrow().as_deref() {
            artifact.closed();
        }
    }

    /// Has it show what's latest as the chat opens with it again, soon after it closed: the end of the
    /// conversation, and the artifact's data (ART-8, ART-11).
    pub fn reopened(&self) {
        self.open.set(true);
        if let Some(chat) = self.content() {
            if chat.window.borrow().later {
                self.shown.take();
                chat.window.take();
            }
            chat.scroll_to_end();
        }
        if let Some(artifact) = self.artifact.borrow().as_deref() {
            // This makes up for any refresh asked for while it was closed.
            self.activity.borrow_mut().refreshed = self.server.activity().refreshed;
            artifact.reopened();
        }
    }

    fn content(&self) -> Option<Rc<ChatView>> {
        self.content.shown()
    }

    fn scroll_to_end(&self) {
        if let Some(chat) = self.content() { chat.scroll_to_end(); }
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
        if self.tasks.contains(session) || self.conversations.nested(session) {
            return;
        }
        self.conversations.toggle_pin(session);
    }

    /// Removes [session] from the list immediately, stopping any active run and switching to
    /// New conversation if open, with an Undo toast that permanently erases history on dismiss.
    pub fn delete_conversation(self: &Rc<Self>, session: String, title: String) {
        if self.tasks.contains(&session) || self.conversations.nested(&session) {
            return;
        }
        self.server.stop_all_in(&session);
        let was_open = self.server.shown().as_deref() == Some(session.as_str());
        if was_open {
            self.state.viewing.replace(None);
            self.server.new_conversation();
        }
        self.conversations.hide(&session);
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
                    undo_panel.conversations.restore(&undo_session);
                    if was_open && undo_panel.server.shown().is_none() {
                        undo_panel.server.resume(&undo_session);
                    }
                    undo_panel.show(None);
                }),
            }),
            Some(Box::new(move || {
                commit_panel.conversations.commit(&commit_session);
                commit_panel.show(None);
            })),
        );
    }

    /// Sizes the card for a screen [height] pixels tall: the size it then is, border and all. The
    /// conversation's side takes what the sidebar leaves of it, so nothing inside makes it bigger.
    pub fn fit(&self, height: i32) -> (i32, i32) {
        let sidebar = if self.sidebar.get_visible() { theme::SIDEBAR_WIDTH } else { 0 };
        let artifact = if self.beside() { theme::CONVERSATION_WIDTH } else { 0 };
        let size = (theme::RAIL_WIDTH + sidebar + artifact + theme::CONVERSATION_WIDTH, theme::PANEL_TALLEST.min(height - 2 * theme::SPACE_M));
        self.card.set_size_request(size.0, size.1);
        size
    }

    /// Readies the card for its window ([windowed]) or for the stage: its look, the Pop out button, and
    /// what Saambha is doing in the header, which the dot shows otherwise.
    pub fn set_windowed(&self, windowed: bool) {
        self.header.set_windowed(&self.card, windowed);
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
        let Some(content) = self.content().filter(|c| !c.sticking()) else {
            moved(); // the end stays in view
            return;
        };
        let adjustment = self.scroller.vadjustment();
        let anchor = chat::anchor(&rows(&content.chat), adjustment.value());
        moved();
        let Some(anchor) = anchor else { return };
        // Each frame until the rows are laid out at the new width and stay put.
        let (last, frames) = (std::cell::Cell::new(None), std::cell::Cell::new(0));
        content.chat.add_tick_callback(move |chat, _| {
            let target = chat::anchored(&rows(chat), anchor);
            adjustment.set_value(target);
            frames.set(frames.get() + 1);
            let settled = last.get() == Some(target) && (adjustment.value() - target).abs() < 0.5;
            last.set(Some(target));
            if settled || frames.get() > KEEP_SCROLL_FRAMES { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }

    /// Opens the sidebar on [section].
    fn open_section(self: &Rc<Self>, section: Section) {
        self.state.section.set(section);
        if section != Section::Artifacts {
            self.close_artifact();
            self.show(None);
        }
        self.set_listed(true);
    }

    /// Says [why] a harness couldn't run a command, with a link to where that's put right (SETUP-9).
    fn show_unready(self: &Rc<Self>, why: &str) {
        let panel = Rc::downgrade(self);
        self.show_toast(why, Some(ToastAction {
            label: "Settings → Harnesses & models".into(),
            run: Box::new(move || if let Some(panel) = panel.upgrade() {
                panel.state.settings_page.set(settings::HARNESSES);
                panel.open_section(Section::Settings);
            }),
        }), None);
    }

    /// Opens the sidebar ([listed]) on its section, or puts it away, and keeps that for next time.
    fn set_listed(self: &Rc<Self>, listed: bool) {
        let resized = self.sidebar.get_visible() != listed;
        if self.views.visible_child_name().as_deref() == Some("settings") && (!listed || self.state.section.get() != Section::Settings) {
            self.composer.refresh_choices();
            self.show(None); // its model's threshold may have changed
        }
        self.sidebar.set_visible(listed);
        self.listing.save(&listed);
        self.show_sidebar();
        if resized {
            (self.resized)();
        }
    }

    /// The sidebar's section, and the header's toggle and the rail marked for whether it's open and on what.
    fn show_sidebar(self: &Rc<Self>) {
        let (listed, shown) = (self.sidebar.get_visible(), self.state.section.get());
        self.sections.set_visible_child_name(shown.name());
        self.show_main(listed && shown == Section::Settings);
        self.header.sidebar_open(listed);
        for (button, section) in self.rail.iter().zip(Section::ALL) {
            mark_pressed(button, listed && section == shown);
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
        self.composer.focus();
        self.composer.refresh_choices();
    }

    /// Applies [status] to the header indicator without refreshing the full view.
    fn apply_status(&self, status: &Activity) {
        if status.branch_failures > self.activity.borrow().branch_failures {
            self.show_toast("Couldn’t copy the session. No branch was created.", None, None);
        }
        let open = self.state.artifact.borrow().as_ref().map(|open| open.slug.clone());
        let refreshes = |activity: &Activity| open.as_ref().and_then(|slug| activity.refreshed.get(slug)).copied();
        let refreshed = refreshes(status) != refreshes(&self.activity.borrow());
        *self.activity.borrow_mut() = status.clone();
        if refreshed && let Some(artifact) = self.artifact.borrow().as_deref() {
            artifact.refresh(open.as_deref());
        }
        self.header.show_activity(&self.hosts.seen(status));
    }

    /// Shows [status] (else keeps what's shown), the conversations, the current one and its title, and
    /// how much of the model's context it leaves. What's gathered from the history shows once it's read.
    pub fn show(self: &Rc<Self>, status: Option<&Activity>) {
        if let Some(status) = status {
            self.apply_status(status);
        }
        let current = self.current();
        self.composer.shows(current.clone());
        // Only update live activity synchronously for the conversation already rendered in [chat];
        // when switching conversations, show_view swaps messages and activity together.
        if self.rendered.borrow().as_ref() == Some(&current) {
            self.show_activity(current.as_deref(), false);
        } else if let Some(chat) = self.content() {
            chat.show_draft(None);
        }
        self.refresh(Panel::show_view);
    }

    /// Applies a live [status] broadcast while the panel is open, skipping the full `server.view()`
    /// refresh when only mid-run tool steps changed.
    pub fn update_status(self: &Rc<Self>, status: &Activity) {
        let prev = self.activity.borrow().clone();
        let prev_current = self.composer.current();
        self.apply_status(status);
        if prev.changes != status.changes {
            self.follow_selected_chat();
            self.composer.refresh_choices();
        }
        let current = self.current();
        self.composer.shows(current.clone());
        self.show_activity(current.as_deref(), false);
        if self.refreshes.get() == 0 || needs_view_refresh(&prev, status, prev_current.as_deref(), current.as_deref()) {
            self.refresh(Panel::show_view);
        }
    }

    /// Whether the latest view asked for has arrived and been shown.
    pub fn settled(&self) -> bool {
        self.refreshed.get() == self.refreshes.get()
    }

    /// What goes on in [current]: its steps, and Stop and Pause.
    fn show_activity(&self, current: Option<&str>, history_loaded: bool) {
        let activity = self.activity.borrow().clone();
        // Each conversation is its own: only the one the command runs in shows its steps and Stop.
        let here = current.and_then(|current| activity.work_in(current));
        if let Some(chat) = self.content() {
            let same = self.rendered.borrow().as_ref().is_some_and(|id| id.as_deref() == current);
            let draft = current.filter(|_| same).and_then(|id| activity.drafts.get(id));
            if !same || history_loaded || draft.is_some() || !chat.draft_saved() {
                chat.show_draft(draft.cloned());
            }
            chat.live.show(here, chat.draft.get_visible());
            let watching: Vec<Watching> = current.map(|c| activity.watching_in(c).into_iter().cloned().collect()).unwrap_or_default();
            chat.show_watching(&watching);
        }
        let running_here = current.is_some_and(|current| activity.running.iter().any(|running| running == current));
        self.composer.activity(activity.speaking, running_here || here.is_some());
    }

    /// Gathers what the panel shows off the main loop, then hands it to [shown], unless a later refresh
    /// was asked for meanwhile.
    fn refresh(self: &Rc<Self>, shown: impl FnOnce(&Rc<Self>, View) + 'static) {
        let refresh = self.refreshes.get() + 1;
        self.refreshes.set(refresh);
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        let viewing = self.state.viewing.borrow().clone();
        let artifact = self.state.artifact.borrow().clone();
        let span = |panel: &Panel| panel.content().and_then(|c| c.window.borrow().span());
        let mut read = span(self);
        glib::spawn_future_local(async move {
            loop {
                let view = server.view(viewing.clone(), read.clone(), artifact.clone()).await;
                let Some(panel) = panel.upgrade() else { return };
                if panel.refreshes.get() != refresh { return; }
                // Paging may have moved either boundary while the snapshot was being read.
                let held = span(&panel);
                if held == read {
                    shown(&panel, view);
                    panel.refreshed.set(refresh);
                    return;
                }
                read = held;
            }
        });
    }

    fn act_on(self: &Rc<Self>, act: Act, message: &Message) {
        match (act, &message.kind) {
            (Act::Steer, Kind::Waiting(id, _)) => self.server.steer(*id),
            (Act::Edit, Kind::Waiting(id, _)) => self.take_out(*id, |panel, said| panel.composer.edit(drafts::Draft::of(&said))),
            (Act::Remove, Kind::Waiting(id, _)) => self.take_out(*id, |_, _| {}),
            (Act::UseAgain, _) => if let Some(chat) = self.content() {
                self.composer.use_again(&chat.text(message));
            },
            (Act::Branch, kind) => if let Some((before, chat)) = message.branch.zip(self.content()) {
                let draft = if *kind == Kind::Reply { drafts::Draft::default() } else { chat.draft_of(message) };
                self.branch(chat.window.borrow().session.clone(), before, draft);
            },
            _ => {}
        }
    }

    /// Takes the waiting message [id] out of the line, for [then] to use what was said if it still waited.
    fn take_out(self: &Rc<Self>, id: u64, then: impl FnOnce(Rc<Self>, String) + 'static) {
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        once(async move { server.take_out(id).await }, move |said| {
            if let Some((panel, said)) = panel.upgrade().zip(said) { then(panel, said); }
        });
    }

    /// Opens a new conversation with what [session] holds before the exchange [before], and [draft] in its input.
    fn branch(self: &Rc<Self>, session: String, before: i64, draft: drafts::Draft) {
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        glib::spawn_future_local(async move {
            server.branch_before(&session, before).await;
            let Some(panel) = panel.upgrade() else { return };
            panel.show_opened();
            if draft != drafts::Draft::default() {
                panel.composer.edit(draft);
            }
        });
    }

    /// Shows the conversation just opened, in place of a task or an artifact.
    fn show_opened(self: &Rc<Self>) {
        self.state.viewing.replace(None);
        self.close_artifact();
        self.show(None);
        self.focus();
    }

    fn show_view(self: &Rc<Self>, view: View) {
        let View { current, listings, tasks, conversation, rows, branchable, task, task_runs, run_task, context, worker, mut artifacts, artifact, chats } = view;
        self.composer.shows(current.clone());
        if current.is_some() && artifact.is_none() {
            self.state.viewing.replace(None); // a conversation opened: leave the task view
        }
        let viewing_task = self.state.viewing.borrow().clone();
        let before = self.rendered.replace(Some(current.clone()));
        if before.is_some_and(|before| before != current) {
            self.composer.refresh_choices(); // this one can run in another harness
        }
        self.tasks.update(&self.activity.borrow(), tasks, current.as_deref(), viewing_task.as_deref());
        self.switcher.update(current.as_deref(), chats);
        artifacts.retain(|artifact| !self.artifacts.hidden(artifact));
        self.conversations.update(&self.activity.borrow(), listings, artifacts.clone(), current.as_deref());
        let open_artifact = artifact.as_ref().map(|page| page.title.clone());
        self.show_artifacts(artifacts, artifact);
        let now = glib::DateTime::now_local().expect("the time now");
        let title = match (&task, &run_task) {
            (Some(task), _) => task_title(&task.name),
            (None, Some(_)) if worker.is_some() => conversation.as_ref().map(|c| c.title.clone()).unwrap_or_default(),
            (None, Some(name)) => match conversation.as_ref().map(|c| c.first_at) {
                Some(time) => format!("{} · {}", task_title(name), chat::when(time, &now)),
                None => task_title(name),
            },
            (None, None) => conversation.as_ref().map(|c| c.title.clone()).filter(|title| !title.is_empty()).unwrap_or_else(|| NEW_CONVERSATION.into()),
        };
        self.header.name(&open_artifact.unwrap_or(title));
        self.composer.update(task.is_none(), context, worker);
        if let Some(task) = task {
            self.show_task_view(task, task_runs);
        } else {
            self.show_chat(conversation.map(|c| c.page).unwrap_or_default(), rows, run_task);
            let activity = self.activity.borrow();
            if let Some((chat, current)) = self.content().zip(current.as_deref()) {
                chat.branchable.set(branchable);
                chat.show_waiting(activity.waiting_in(current), activity.unsteerable.get(current).cloned());
            }
        }
        self.message_bar.settle();
        self.show_activity(current.as_deref(), true);
    }
}

/// Whether a live status change can have altered what `server.view()` gathers (history, sidebar
/// listings, tasks, artifacts, context or worker). Mid-run tool-step updates on already-working conversations
/// don't change any of those; `show_activity` updates the open chat's steps directly.
fn needs_view_refresh(prev: &Activity, next: &Activity, prev_current: Option<&str>, current: Option<&str>) -> bool {
    if prev_current != current
        || prev.running != next.running
        || prev.drafts.iter().any(|(id, draft)| draft.saved() && !next.drafts.contains_key(id))
        || prev.waiting != next.waiting
        || prev.unsteerable != next.unsteerable
        || prev.watching != next.watching
        || prev.titled != next.titled
        || prev.artifacts != next.artifacts
        || prev.changes != next.changes
    {
        return true;
    }
    prev.working.len() != next.working.len()
        || prev.working.iter().zip(&next.working).any(|(a, b)| a.conversation != b.conversation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::Work;

    #[test]
    fn needs_view_refresh_skips_mid_run_tool_step_updates() {
        let step = |what: &str, done: bool| crate::status::Step { note: false, command: None, what: what.into(), done };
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

        // Speaking does not change history or sidebar listings.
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

        // A message comes to wait, or can't be steered: refresh.
        let mut waits = base.clone();
        waits.waiting.push(crate::status::Waiting { id: 1, conversation: "c1".into(), said: "And tea".into(), given: false });
        assert!(needs_view_refresh(&base, &waits, Some("c1"), Some("c1")));
        let mut unsteerable = waits.clone();
        unsteerable.unsteerable.insert("c1".into(), "no".into());
        assert!(needs_view_refresh(&waits, &unsteerable, Some("c1"), Some("c1")));

        // A watch starts: refresh.
        let mut watched = base.clone();
        watched.watching.push(Watching { id: 1, conversation: "c1".into(), command: "gh pr checks".into() });
        assert!(needs_view_refresh(&base, &watched, Some("c1"), Some("c1")));

        // A title arrives: refresh.
        let mut titled = base.clone();
        titled.titled = 1;
        assert!(needs_view_refresh(&base, &titled, Some("c1"), Some("c1")));

        // An artifact is saved or deleted: refresh.
        let mut saved = base.clone();
        saved.artifacts = 1;
        assert!(needs_view_refresh(&base, &saved, Some("c1"), Some("c1")));

        // Something kept is changed, by the API say: refresh.
        let mut changed = base.clone();
        changed.changes = 1;
        assert!(needs_view_refresh(&base, &changed, Some("c1"), Some("c1")));

        // Open conversation switches: refresh.
        assert!(needs_view_refresh(&base, &base, Some("c1"), Some("bg")));
    }
}

