use std::collections::HashSet;

use crate::status::{Activity, Step, Work};
use crate::ui::view::{Listing, TaskListing};

/// A task as listed in the sidebar.
#[derive(PartialEq)]
pub(super) struct ListedTask {
    pub(super) name: String,
    /// Its run conversations, oldest first, then the agents' tasks they started.
    pub(super) sessions: Vec<String>,
    /// Those of [sessions] running now.
    pub(super) running_sessions: Vec<String>,
    /// When its latest finished run ran.
    pub(super) last: Option<f64>,
    /// Whether its timer is on, if it has one.
    pub(super) on: Option<bool>,
    pub(super) running: bool,
    pub(super) mark: Mark,
    pub(super) description: String,
}

impl ListedTask {
    /// [listing] as the sidebar lists it, running while it or any of its conversations is.
    pub(super) fn of(listing: TaskListing, activity: &Activity) -> ListedTask {
        let TaskListing { task, last, subtasks } = listing;
        let sessions: Vec<String> = task.runs.into_iter().chain(subtasks).collect();
        let running_sessions: Vec<String> = sessions.iter().filter(|session| activity.running.contains(*session)).cloned().collect();
        let running = task.running || !running_sessions.is_empty();
        let mark = Mark::of_many(activity, &sessions, running);
        ListedTask { name: task.name, sessions, running_sessions, last, on: task.on, running, mark, description: task.about.description }
    }
}

/// Whether [session] is one of [tasks]': those are kept, neither pinned nor deleted.
pub(super) fn of_a_task(tasks: &[ListedTask], session: &str) -> bool {
    tasks.iter().any(|task| task.sessions.iter().any(|s| s == session))
}

/// A conversation as listed in the sidebar.
#[derive(Debug, PartialEq)]
pub(super) struct ListedConversation {
    pub(super) session: String,
    pub(super) title: String,
    /// The agent whose task it is, if it's a standalone agent conversation.
    pub(super) agent: Option<String>,
    /// When it last said something.
    pub(super) time: f64,
    pub(super) mark: Mark,
    pub(super) pinned: bool,
    /// Number of subtask conversations nested under this parent.
    pub(super) subtask_count: usize,
    /// Whether any subtask conversation nested under this parent is running.
    pub(super) subtasks_running: bool,
    /// Whether this parent's subtask accordion is expanded.
    pub(super) expanded: bool,
}

/// A subtask conversation listed under its expanded parent in the sidebar.
#[derive(Debug, PartialEq)]
pub(super) struct ListedSubtask {
    pub(super) session: String,
    /// The agent it's handed to, if it's an agent's.
    pub(super) agent: Option<String>,
    pub(super) title: String,
    pub(super) running: bool,
    pub(super) mark: Mark,
}

/// A row in the sidebar's Conversations list: a section heading, a conversation, or a nested subtask.
#[derive(Debug, PartialEq)]
pub(super) enum SidebarRow {
    Heading(&'static str),
    Conversation(ListedConversation),
    Subtask(ListedSubtask),
}

/// The mark on a sidebar entry: none, a working indicator while only watched commands run in its conversation, or a
/// working indicator that stops the run under the pointer while one goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Idle,
    Watched,
    Running,
}

impl Mark {
    /// The mark for [session], [running] if a run goes on in it.
    pub(super) fn of(activity: &Activity, session: Option<&str>, running: bool) -> Mark {
        let watched = session.is_some_and(|session| !activity.watching_in(session).is_empty());
        Self::choose(running, watched)
    }

    /// The mark for a task with [sessions], [running] if any run goes on.
    pub(super) fn of_many(activity: &Activity, sessions: &[String], running: bool) -> Mark {
        let watched = sessions.iter().any(|session| !activity.watching_in(session).is_empty());
        Self::choose(running, watched)
    }

    fn choose(running: bool, watched: bool) -> Mark {
        match (running, watched) {
            (true, _) => Mark::Running,
            (false, true) => Mark::Watched,
            (false, false) => Mark::Idle,
        }
    }
}

/// A task's name as a title: "job-search" is "Job search".
pub(super) fn task_title(name: &str) -> String {
    let mut title = name.replace('-', " ");
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    title
}

/// Builds the sidebar's Conversations rows: pinned conversations newest-first under "Pinned",
/// followed by unpinned conversations under "Recent" when any are pinned, hiding pending deletes
/// and expanding nested agent conversations only for parents in [expanded].
pub(super) fn order_conversations(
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
pub(super) fn working_rows(work: Option<&Work>, drafting: bool) -> Vec<Step> {
    let Some(work) = work else { return Vec::new() };
    let mut rows = work.steps.clone();
    if !drafting && !rows.iter().any(|s| !s.done) {
        let label = if rows.is_empty() && !work.task.is_empty() {
            work.task.clone()
        } else {
            "Thinking".to_string()
        };
        rows.push(Step { note: false, what: label, done: false });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::Watching;
    use crate::ui::view::SubtaskRun;

    fn news(subtasks: &[&str]) -> TaskListing {
        let task = crate::tasks::Task { name: "news".into(), on: Some(true), runs: vec!["news-1".into()], running: false, about: Default::default() };
        TaskListing { task, last: Some(1.0), subtasks: subtasks.iter().map(|a| (*a).into()).collect() }
    }

    // TASK-4
    #[test]
    fn a_task_runs_while_an_agents_task_its_run_started_does() {
        let activity = Activity { running: vec!["apply".into()], ..Activity::default() };

        let listed = ListedTask::of(news(&["apply"]), &activity);
        let idle = ListedTask::of(news(&[]), &activity);

        assert_eq!((listed.running, listed.mark, listed.running_sessions), (true, Mark::Running, vec!["apply".to_string()]));
        assert_eq!((idle.running, idle.mark), (false, Mark::Idle));
    }

    // TASK-5
    #[test]
    fn an_agents_task_a_run_started_is_neither_pinned_nor_deleted() {
        let tasks = [ListedTask::of(news(&["apply"]), &Activity::default())];

        assert!(of_a_task(&tasks, "news-1"));
        assert!(of_a_task(&tasks, "apply"));
        assert!(!of_a_task(&tasks, "chat"));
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
        assert_eq!(working_rows(Some(&work), false), vec![Step { note: false, what: "Thinking".into(), done: false }]);

        let compacting = Work { conversation: "c1".into(), task: "Compacting".into(), steps: Vec::new() };
        assert_eq!(working_rows(Some(&compacting), false), vec![Step { note: false, what: "Compacting".into(), done: false }]);
    }

    #[test]
    fn working_rows_does_not_duplicate_indicator_while_a_tool_step_runs() {
        let steps = vec![
            Step { note: false, what: "skill spotify".into(), done: true },
            Step { note: false, what: "bash: playerctl play".into(), done: false },
        ];
        let work = Work { conversation: "c1".into(), task: "Running bash: playerctl play".into(), steps: steps.clone() };
        assert_eq!(working_rows(Some(&work), false), steps);
    }

    #[test]
    fn working_rows_appends_thinking_indicator_once_all_steps_finish() {
        let steps = vec![Step { note: false, what: "skill spotify".into(), done: true }];
        let work = Work { conversation: "c1".into(), task: "Running skill spotify".into(), steps };
        assert_eq!(working_rows(Some(&work), true), work.steps);
        assert_eq!(working_rows(Some(&work), false), vec![
            Step { note: false, what: "skill spotify".into(), done: true },
            Step { note: false, what: "Thinking".into(), done: false },
        ]);
    }

    #[test]
    fn working_rows_is_empty_when_not_working() {
        assert!(working_rows(None, false).is_empty());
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
}
