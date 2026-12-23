//! The chat panel's card: the conversations on the left (unless put away), and beside them what Saambha
//! is doing, the current conversation, a box to type a command in with how much of the model's context
//! it fills and the harness and model under it, and what else can be done about it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;

use crate::agents::team::Worker;
use crate::status::{Activity, State, Step, Watching};
use crate::ui::chat;
use crate::ui::dot;
use crate::ui::icon;
use crate::ui::saved::Saved;
use crate::ui::server::{Server, TaskRun, View};
use crate::ui::theme;
use agents::AgentsSection;
use settings::SettingsSection;
use chat_view::{end, rows};
use listing::{ListedTask, SidebarRow, of_a_task, task_title};
use sidebar::{Section, mark_on};
use tasks::running;
pub use toast::{Toast, ToastAction};

mod agents;
mod build;
mod composer;
mod chat_view;
mod drafts;
mod settings;
mod faded;
mod listing;
mod reveal;
mod sidebar;
mod tasks;
mod toast;
mod widgets;
mod window;

/// What the chat pane currently shows: either a conversation or a task's run list.
#[derive(PartialEq)]
enum Shown {
    /// What it holds is in [Panel::window].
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

#[derive(Default)]
pub struct PanelState {
    section: std::cell::Cell<Section>,
    settings_page: std::cell::Cell<i32>,
    viewing: RefCell<Option<String>>,
    drafts: RefCell<drafts::Drafts>,
    attached: RefCell<Vec<std::path::PathBuf>>,
    buffer: gtk::TextBuffer,
}

pub struct Panel {
    server: Server,
    card: gtk::Box,
    sidebar: gtk::Box,
    /// The sidebar's sections, one shown at a time; the rail's buttons for them, in [Section::ALL]'s
    /// order; and the one shown, or last shown while the sidebar is put away.
    sections: gtk::Stack,
    rail: [gtk::Button; 4],
    agents: Rc<AgentsSection>,
    settings: Rc<SettingsSection>,
    /// The conversation, or the Settings page picked, while the sidebar's on Settings.
    views: gtk::Stack,
    state: Rc<PanelState>,
    changed: Option<glib::SignalHandlerId>,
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
    /// How far from the chat's end the view was when rows were added above it, to keep it there.
    anchor: Rc<std::cell::Cell<Option<f64>>>,
    /// Whether [Panel::show_older] is waiting for the chat to be laid out.
    loading: Rc<std::cell::Cell<bool>>,
    /// Generic floating toast overlay at the bottom of the conversation pane.
    toast: Rc<Toast>,
    /// Pinned conversation session IDs, kept across restarts.
    pinned_sessions: RefCell<HashSet<String>>,
    pinned_file: Saved<HashSet<String>>,
    /// Conversations hidden pending Undo dismissal before permanent history removal.
    pending_deletes: RefCell<HashSet<String>>,
    /// Parent conversation sessions whose nested agents accordion is expanded in the sidebar.
    expanded_conversations: RefCell<HashSet<String>>,
    /// Task run sessions whose nested agents accordion is expanded in the task view.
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
    attachments: gtk::Box,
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
    /// What the chat holds of the conversation shown.
    window: Rc<RefCell<window::Window>>,
    /// Whether a page of exchanges before those read is being read.
    reading: std::cell::Cell<bool>,
    /// The conversation the chat shows (None: New conversation), which what's typed goes to.
    current: RefCell<Option<String>>,
    /// The conversation whose messages are rendered in [chat] (None before the first view).
    rendered: RefCell<Option<Option<String>>>,
    /// The latest of the views asked for: only it is shown, however they come back.
    refreshes: std::cell::Cell<u64>,
    /// The latest refresh shown.
    refreshed: std::cell::Cell<u64>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.models_popup.unparent();
        self.state.buffer.disconnect(self.changed.take().unwrap());
    }
}

impl Panel {
    pub(super) fn latest(&self) {
        if self.window.borrow().later {
            self.shown.take();
            self.window.take();
        }
        self.scroll_to_end();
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
            self.state.viewing.replace(None);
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
    fn set_listed(self: &Rc<Self>, listed: bool) {
        let resized = self.sidebar.get_visible() != listed;
        if self.views.visible_child_name().as_deref() == Some("settings") && (!listed || self.state.section.get() != Section::Settings) {
            self.refresh_choices();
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
        if listed && shown == Section::Agents {
            self.agents.show();
        } else if listed && shown == Section::Settings
            && self.views.visible_child_name().as_deref() != Some("settings") {
            self.settings.reopen();
        }
        self.sections.set_visible_child_name(shown.name());
        self.views.set_visible_child_name(if listed && shown == Section::Settings { "settings" } else { "chat" });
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
        self.refresh_choices();
    }

    /// Applies [status] to the header indicator without refreshing the full view.
    fn apply_status(&self, status: &Activity) {
        if status.branch_failures > self.activity.borrow().branch_failures {
            self.show_toast("Couldn’t copy the session. No branch was created.", None, None);
        }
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
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        let viewing = self.state.viewing.borrow().clone();
        let read = self.window.borrow().span();
        glib::spawn_future_local(async move {
            let view = server.view(viewing, read).await;
            let Some(panel) = panel.upgrade() else { return };
            if panel.refreshes.get() == refresh {
                shown(&panel, view);
                panel.refreshed.set(refresh);
            }
        });
    }

    fn show_view(self: &Rc<Self>, view: View) {
        let View { current, listings, tasks, conversation, rows, task, task_runs, run_task, context, worker } = view;
        self.shows(current.clone());
        if current.is_some() {
            self.state.viewing.replace(None); // a conversation opened: leave the task view
        }
        let viewing_task = self.state.viewing.borrow().clone();
        *self.rendered.borrow_mut() = Some(current.clone());
        self.show_activity(current.as_deref());
        self.show_conversations(&listings, current.as_deref());
        self.show_tasks(tasks, current.as_deref(), viewing_task.as_deref());
        let now = glib::DateTime::now_local().expect("the time now");
        let title = match (&task, &run_task) {
            (Some(task), _) => task_title(&task.name),
            (None, Some(_)) if worker.is_some() => conversation.as_ref().map(|c| c.title.clone()).unwrap_or_default(),
            (None, Some(name)) => match conversation.as_ref().map(|c| c.first_at) {
                Some(time) => format!("{} · {}", task_title(name), chat::when(time, &now)),
                None => task_title(name),
            },
            (None, None) => conversation.as_ref().map(|c| c.title.clone()).filter(|title| !title.is_empty()).unwrap_or_else(|| "New conversation".into()),
        };
        self.title.set_label(&title);
        self.title.set_tooltip_text(Some(&title));
        let footer_was_visible = self.footer.get_visible();
        self.footer.set_visible(task.is_none());
        if !footer_was_visible && task.is_none() {
            self.text.grab_focus();
        }
        if let Some(task) = task {
            self.show_task_view(task, task_runs);
        } else {
            self.show_chat(conversation.map(|c| c.page).unwrap_or_default(), rows, run_task);
        }
        self.shown_context.set(context);
        self.show_context();
        self.worker.replace(worker);
        self.show_running();
    }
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
    use crate::status::Work;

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

