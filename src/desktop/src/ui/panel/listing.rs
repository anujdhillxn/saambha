use std::collections::{HashMap, HashSet};

use crate::artifacts::Listed;
use crate::status::{Activity, Step, Work};
use crate::ui::icon::{self, Strokes};
use crate::listings::{Kind, Listing, TaskListing};

use super::show_more::subtasks_shown;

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
    /// Whether its schedule is on, if it has one.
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
    /// When it last said something, as shown.
    pub(super) when: String,
    pub(super) mark: Mark,
    pub(super) pinned: bool,
    pub(super) kind: Kind,
    /// Number of subtask conversations nested under this parent.
    pub(super) subtask_count: usize,
    /// Whether any subtask conversation nested under this parent is running.
    pub(super) subtasks_running: bool,
}

impl ListedConversation {
    /// A task's or an artifact's is neither pinned, branched nor deleted.
    pub(super) fn has_menu(&self) -> bool {
        self.kind == Kind::Own
    }

    pub(super) fn kind_icon(&self) -> Option<(Strokes, &'static str)> {
        match self.kind {
            Kind::Own => None,
            Kind::TaskRun => Some((icon::TASKS, "Task")),
            Kind::Artifact => Some((icon::ARTIFACTS, "Artifact")),
        }
    }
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

/// A row in the sidebar's Conversations list: a section heading, a conversation, a nested subtask, or the
/// button for more of the subtasks of the conversation named.
#[derive(Debug, PartialEq)]
pub(super) enum SidebarRow {
    Heading(&'static str),
    Conversation(ListedConversation),
    Subtask(ListedSubtask),
    MoreSubtasks(String),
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

/// What the sidebar's Conversations can list, each while it's checked in the Show menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Category {
    /// The user's own.
    Conversations,
    Tasks,
    Artifacts,
}

impl Category {
    pub(super) const ALL: [Category; 3] = [Category::Conversations, Category::Tasks, Category::Artifacts];
    /// Those checked at first.
    pub(super) const DEFAULT: [Category; 1] = [Category::Conversations];

    /// Whether it lists [conversation], [artifacts] being those shown.
    fn lists(self, conversation: &Listing, artifacts: &[Listed]) -> bool {
        match self {
            Category::Conversations => conversation.kind == Kind::Own,
            Category::Tasks => conversation.kind == Kind::TaskRun,
            Category::Artifacts => conversation.artifact.as_ref().is_some_and(|slug| artifacts.iter().any(|artifact| artifact.slug == *slug)),
        }
    }
}

/// Those of [conversations] any of [categories] lists with [query] in their title or a subtask's.
pub(super) fn sought<'a>(conversations: &'a [Listing], artifacts: &[Listed], categories: &[Category], query: &str) -> Vec<&'a Listing> {
    let query = query.to_lowercase();
    let listed = |c: &Listing| categories.iter().any(|category| category.lists(c, artifacts));
    let titled = |title: &str| title.to_lowercase().contains(&query);
    conversations.iter().filter(|c| listed(c) && (titled(&c.title) || c.subtasks.iter().any(|subtask| titled(&subtask.title)))).collect()
}

/// The top-level [conversations] in the order listed, each with whether it's in [pinned]: those that are, then the
/// rest, both newest first, without those in [pending_deletes].
pub(super) fn order_conversations<'a>(conversations: impl IntoIterator<Item = &'a Listing>, pinned: &HashSet<String>, pending_deletes: &HashSet<String>) -> Vec<(&'a Listing, bool)> {
    let kept = conversations.into_iter().filter(|l| !pending_deletes.contains(&l.session));
    let (pinned, recent): (Vec<_>, Vec<_>) = kept.map(|l| (l, pinned.contains(&l.session))).partition(|(_, pinned)| *pinned);
    pinned.into_iter().chain(recent).collect()
}

/// The heading above the conversation [at] of [top], as ordered, if it's the first in its section; none while
/// nothing is pinned.
pub(super) fn heading(top: &[(&Listing, bool)], at: usize) -> Option<&'static str> {
    let pinned = top[at].1;
    (top[0].1 && (at == 0 || top[at - 1].1 != pinned)).then_some(if pinned { "Pinned" } else { "Recent" })
}

/// The rows of [top], as ordered: its conversations under their headings, with the subtasks of those in
/// [expanded] nested under them, as many as are in [subtasks_loaded] or show at first. [when] says a time.
pub(super) fn sidebar_rows(top: &[(&Listing, bool)], expanded: &HashSet<String>, subtasks_loaded: &HashMap<String, usize>,
                           activity: &Activity, when: impl Fn(f64) -> String) -> Vec<SidebarRow> {
    let mut rows = Vec::new();
    for (at, &(l, pinned)) in top.iter().enumerate() {
        rows.extend(heading(top, at).map(SidebarRow::Heading));
        rows.push(SidebarRow::Conversation(ListedConversation {
            session: l.session.clone(),
            title: l.title.clone(),
            agent: l.agent.clone(),
            when: when(l.last_at),
            mark: Mark::of(activity, Some(&l.session), activity.running.contains(&l.session)),
            pinned,
            kind: l.kind,
            subtask_count: l.subtasks.len(),
            subtasks_running: l.subtasks.iter().any(|a| activity.running.contains(&a.session)),
        }));
        if l.subtasks.is_empty() || !expanded.contains(&l.session) {
            continue;
        }
        let shown = subtasks_shown(l.subtasks.len(), subtasks_loaded.get(&l.session).copied());
        rows.extend(l.subtasks[..shown].iter().map(|a| {
            let running = activity.running.contains(&a.session);
            SidebarRow::Subtask(ListedSubtask {
                session: a.session.clone(),
                agent: a.agent.clone(),
                title: a.title.clone(),
                running,
                mark: Mark::of(activity, Some(&a.session), running),
            })
        }));
        if shown < l.subtasks.len() {
            rows.push(SidebarRow::MoreSubtasks(l.session.clone()));
        }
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
        rows.push(Step { note: false, command: None, what: label, done: false });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::Watching;
    use crate::listings::SubtaskRun;

    fn news(subtasks: &[&str]) -> TaskListing {
        let task = crate::tasks::Task { name: "news".into(), on: Some(true), runs: vec!["news-1".into()], running: false, about: Default::default(), plan: Default::default() };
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
        assert_eq!(working_rows(Some(&work), false), vec![Step { note: false, command: None, what: "Thinking".into(), done: false }]);

        let compacting = Work { conversation: "c1".into(), task: "Compacting".into(), steps: Vec::new() };
        assert_eq!(working_rows(Some(&compacting), false), vec![Step { note: false, command: None, what: "Compacting".into(), done: false }]);
    }

    #[test]
    fn working_rows_does_not_duplicate_indicator_while_a_tool_step_runs() {
        let steps = vec![
            Step { note: false, command: None, what: "skill spotify".into(), done: true },
            Step { note: false, command: None, what: "bash: playerctl play".into(), done: false },
        ];
        let work = Work { conversation: "c1".into(), task: "Running bash: playerctl play".into(), steps: steps.clone() };
        assert_eq!(working_rows(Some(&work), false), steps);
    }

    #[test]
    fn working_rows_appends_thinking_indicator_once_all_steps_finish() {
        let steps = vec![Step { note: false, command: None, what: "skill spotify".into(), done: true }];
        let work = Work { conversation: "c1".into(), task: "Running skill spotify".into(), steps };
        assert_eq!(working_rows(Some(&work), true), work.steps);
        assert_eq!(working_rows(Some(&work), false), vec![
            Step { note: false, command: None, what: "skill spotify".into(), done: true },
            Step { note: false, command: None, what: "Thinking".into(), done: false },
        ]);
    }

    #[test]
    fn working_rows_is_empty_when_not_working() {
        assert!(working_rows(None, false).is_empty());
    }

    fn listing(session: &str, time: f64, subtasks: Vec<SubtaskRun>) -> Listing {
        Listing { session: session.into(), kind: Kind::Own, title: session.into(), first_at: time, last_at: time, first_answered: true, agent: None, task: None, artifact: None, subtasks }
    }

    /// The rows of the first [shown] of [listings], in short.
    fn rows(listings: &[Listing], shown: usize, pinned: &[&str], pending: &[&str], expanded: &[&str], subtasks_loaded: &[(&str, usize)]) -> Vec<String> {
        let set = |of: &[&str]| of.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
        let top = order_conversations(listings, &set(pinned), &set(pending));
        let activity = Activity { running: vec!["a2".into()], ..Activity::default() };
        let subtasks_loaded = subtasks_loaded.iter().map(|(session, loaded)| (session.to_string(), *loaded)).collect();
        sidebar_rows(&top[..shown], &set(expanded), &subtasks_loaded, &activity, |time| time.to_string()).into_iter().map(|row| match row {
            SidebarRow::Heading(h) => format!("#{h}"),
            SidebarRow::Conversation(c) => {
                let subtasks = if c.subtask_count > 0 { format!(":{}", c.subtask_count) } else { String::new() };
                format!("{}{subtasks}{}{}", c.session, if c.pinned { " pinned" } else { "" }, if c.subtasks_running { " running" } else { "" })
            }
            SidebarRow::Subtask(a) => format!(">{}{}{}", a.session, a.agent.map(|agent| format!(" by {agent}")).unwrap_or_default(), if a.running { " running" } else { "" }),
            SidebarRow::MoreSubtasks(parent) => format!("<{parent}>"),
        }).collect()
    }

    // CHAT-8, CHAT-9
    #[test]
    fn pinned_conversations_come_above_recent_ones_without_pending_deletes() {
        let listings = ["c3", "c2", "c1"].map(|session| listing(session, 1.0, vec![]));

        assert_eq!(rows(&listings, 3, &[], &[], &[], &[]), ["c3", "c2", "c1"]);
        assert_eq!(rows(&listings, 3, &["c1", "c3"], &[], &[], &[]), ["#Pinned", "c3 pinned", "c1 pinned", "#Recent", "c2"]);
        assert_eq!(rows(&listings, 2, &["c1", "c3"], &["c2"], &[], &[]), ["#Pinned", "c3 pinned", "c1 pinned"]);
    }

    // CHAT-36
    #[test]
    fn recent_conversations_come_under_their_heading_once_shown() {
        let listings = ["c4", "c3", "c2", "c1"].map(|session| listing(session, 1.0, vec![]));

        assert_eq!(rows(&listings, 1, &["c1"], &[], &[], &[]), ["#Pinned", "c1 pinned"]);
        assert_eq!(rows(&listings, 3, &["c1"], &[], &[], &[]), ["#Pinned", "c1 pinned", "#Recent", "c4", "c3"]);
    }

    // CHAT-35
    #[test]
    fn a_search_and_the_checked_categories_pick_what_is_listed() {
        let of = |session: &str, kind: Kind, title: &str| Listing { kind, title: title.into(), ..listing(session, 1.0, vec![]) };
        let subtask = SubtaskRun { session: "s".into(), agent: None, title: "Opening Hours".into(), time: 1.0 };
        let conversations = [
            Listing { subtasks: vec![subtask], ..of("mine", Kind::Own, "Été plans") },
            of("run", Kind::TaskRun, "Job search"),
            of("other", Kind::Own, "Budget"),
            Listing { artifact: Some("a".into()), ..of("owned", Kind::Artifact, "Chart hours") },
            Listing { artifact: Some("b".into()), ..of("deleted", Kind::Artifact, "Of an artifact being deleted") },
        ];
        let artifacts = [Listed { slug: "a".into(), title: "A".into(), subtitle: String::new(), version: 1, updated_at: 1.0 }];
        let shown = |categories: &[Category], query: &str| sought(&conversations, &artifacts, categories, query).iter().map(|c| c.session.as_str()).collect::<Vec<_>>();

        assert_eq!(shown(&Category::DEFAULT, ""), ["mine", "other"]);
        assert_eq!(shown(&Category::DEFAULT, "éTÉ"), ["mine"]);
        assert_eq!(shown(&Category::DEFAULT, "hours"), ["mine"], "by its subtask's title");
        assert_eq!(shown(&[Category::Tasks], ""), ["run"]);
        assert_eq!(shown(&[Category::Artifacts], ""), ["owned"]);
        assert_eq!(shown(&[Category::Tasks, Category::Artifacts], ""), ["run", "owned"]);
        assert_eq!(shown(&Category::ALL, ""), ["mine", "run", "other", "owned"]);
        assert_eq!(shown(&Category::ALL, "HOURS"), ["mine", "owned"]);
        assert!(shown(&[], "").is_empty());
        assert!(shown(&[Category::Tasks], "hours").is_empty());

        let empty = HashSet::new();
        let top = order_conversations(sought(&conversations, &artifacts, &Category::ALL, ""), &empty, &empty);
        let rows = sidebar_rows(&top, &empty, &HashMap::new(), &Activity::default(), |t| t.to_string());
        let told: Vec<_> = rows.iter().map(|row| match row {
            SidebarRow::Conversation(c) => (c.has_menu(), c.kind_icon()),
            other => panic!("not a conversation: {other:?}"),
        }).collect();
        assert_eq!(told, [(true, None), (false, Some((icon::TASKS, "Task"))), (true, None), (false, Some((icon::ARTIFACTS, "Artifact")))]);
    }

    // CHAT-19
    #[test]
    fn subtasks_show_under_an_expanded_parent_ten_at_first() {
        let subtasks = |count: usize| (1..=count).rev()
            .map(|n| SubtaskRun { session: format!("a{n}"), agent: None, title: String::new(), time: n as f64 }).collect::<Vec<_>>();
        let few = [listing("c2", 20.0, vec![]), listing("c1", 10.0, vec![
            SubtaskRun { session: "a2".into(), agent: None, title: "Look up".into(), time: 12.0 },
            SubtaskRun { session: "a1".into(), agent: Some("saambha-code".into()), title: "Fix".into(), time: 11.0 },
        ])];
        let many = [listing("c1", 10.0, subtasks(12))];

        assert_eq!(rows(&few, 2, &[], &[], &[], &[]), ["c2", "c1:2 running"], "collapsed by default");
        assert_eq!(rows(&few, 2, &[], &[], &["c1"], &[]), ["c2", "c1:2 running", ">a2 running", ">a1 by saambha-code"]);
        let first = rows(&many, 1, &[], &[], &["c1"], &[]);
        assert_eq!((first.len(), &first[1], &first[10], &first[11]), (12, &">a12".into(), &">a3".into(), &"<c1>".into()));
        let all = rows(&many, 1, &[], &[], &["c1"], &[("c1", 12)]);
        assert_eq!((all.len(), &all[..11], &all[11..]), (13, &first[..11], &[">a2 running".to_string(), ">a1".into()][..]));
    }
}
