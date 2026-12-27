//! The panel snapshot assembled from conversation and task data.

use std::collections::{HashMap, HashSet};

use crate::agent::Context;
use crate::agents::team::Worker;
use crate::artifact_chats::Chats;
use crate::artifacts::{Artifacts, Listed};
use crate::history::{Page, Summary};
use crate::tasks::Task;

pub(super) const NEW_CONVERSATION: &str = "New conversation";

/// What a conversation is of: only the user's own are in the sidebar's Conversations unfiltered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Own,
    TaskRun,
    Artifact,
}

/// A conversation as the sidebar lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub session: String,
    pub kind: Kind,
    pub title: String,
    /// When it last said something.
    pub time: f64,
    /// The agent whose task it is, if it's one.
    pub agent: Option<String>,
    /// Subtask conversations started from this one (and by those), newest first.
    pub subtasks: Vec<SubtaskRun>,
}

/// The subtasks, plain or an agent's, by their conversations.
#[derive(Default)]
pub(super) struct Subtasks {
    /// Each one's parent.
    pub(super) parents: HashMap<String, String>,
    /// The agent of each that's an agent's.
    pub(super) agents: HashMap<String, String>,
}

/// [conversations] (the latest first), each of [subtasks] grouped under its ancestor conversation (newest
/// first); one whose ancestor isn't listed stands on its own. Each is named as [name] says, and of the [kind] said.
fn nest(conversations: &[Summary], subtasks: &Subtasks, name: &dyn Fn(&Summary) -> String, kind: &dyn Fn(&str) -> Kind) -> Vec<Listing> {
    let Subtasks { parents, agents } = subtasks;
    let listed = |session: &str| conversations.iter().any(|c| c.session == session);
    let has_listed_ancestor = |session: &str| {
        let mut cur = session;
        let mut seen = HashSet::new();
        while let Some(parent) = parents.get(cur) {
            if !seen.insert(parent.as_str()) {
                return false;
            }
            if listed(parent) {
                return true;
            }
            cur = parent;
        }
        false
    };
    let started_at = |session: &str| conversations.iter().find(|c| c.session == session).map_or(0.0, |c| c.first_at);
    conversations.iter().filter(|c| !has_listed_ancestor(&c.session)).map(|top| {
        let mut nested: Vec<SubtaskRun> = crate::agents::team::started_from(std::slice::from_ref(&top.session), parents)
            .into_iter()
            .filter(|s| listed(s))
            .map(|session| SubtaskRun {
                agent: agents.get(&session).cloned(),
                title: conversations.iter().find(|c| c.session == session).map(name).unwrap_or_default(),
                time: started_at(&session),
                session,
            })
            .collect();
        nested.sort_by(|a, b| b.time.total_cmp(&a.time));
        Listing {
            session: top.session.clone(),
            kind: kind(&top.session),
            title: name(top),
            time: top.last_at,
            agent: agents.get(&top.session).cloned(),
            subtasks: nested,
        }
    }).collect()
}

/// One run of a scheduled task, for the task's view.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskRun {
    pub session: String,
    /// When the run started.
    pub time: f64,
    /// Whether the run has produced a reply yet.
    pub finished: bool,
    /// Short plain-text preview of the run's reply.
    pub preview: String,
    /// The subtasks it started (and those they started), newest first.
    pub subtasks: Vec<SubtaskRun>,
}

/// A subtask nested under the conversation or task run that started it.
#[derive(Clone, Debug, PartialEq)]
pub struct SubtaskRun {
    pub session: String,
    /// The agent it's handed to, if it's an agent's.
    pub agent: Option<String>,
    pub title: String,
    /// When it started.
    pub time: f64,
}

/// A scheduled task as the sidebar lists it.
pub struct TaskListing {
    pub task: Task,
    /// When its latest finished run ran, if any.
    pub last: Option<f64>,
    /// The subtasks its runs started.
    pub subtasks: Vec<String>,
}

/// A task's name as a title: "job-search" is "Job search".
pub(super) fn task_title(name: &str) -> String {
    let mut title = name.replace('-', " ");
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    title
}

/// The longest preview shown on a task run link, in characters.
const RUN_PREVIEW_CHARS: usize = 120;

/// Short plain-text preview of a run's reply: its first exchange's [reply] and [details].
pub fn run_preview(reply: &str, details: &str) -> String {
    let raw = if !reply.is_empty() {
        reply.to_string()
    } else if !details.is_empty() {
        let text = json_blocks::saved::as_text(details);
        if text.is_empty() { details.to_string() } else { text }
    } else {
        return String::new();
    };
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= RUN_PREVIEW_CHARS {
        collapsed
    } else {
        let mut s: String = collapsed.chars().take(RUN_PREVIEW_CHARS - 1).collect();
        s.push('…');
        s
    }
}

/// What the panel shows, at one moment.
pub struct View {
    /// The conversation open, the one beside the artifact if one is (None for New conversation or a task's view).
    pub current: Option<String>,
    /// Every conversation, of any [Kind], the latest first.
    pub listings: Vec<Listing>,
    pub tasks: Vec<TaskListing>,
    /// The open conversation, and its page's rows ready to build (formatted off the main loop), each
    /// with its exchange.
    pub conversation: Option<Opened>,
    pub rows: Vec<(i64, crate::ui::chat::Row)>,
    /// The task being viewed (details card and run list), when opened from the sidebar.
    pub task: Option<Task>,
    /// The runs of [task], newest first.
    pub task_runs: Vec<TaskRun>,
    /// The task whose run conversation [current] is, or whose run started the subtask it is, if any.
    pub run_task: Option<String>,
    /// How much of the model's context the open conversation fills, where the harness knows.
    pub context: Option<Context>,
    /// Who works on the open conversation, if it's an agent's task.
    pub worker: Option<Worker>,
    /// The artifacts saved, in order, and the one open.
    pub artifacts: Vec<Listed>,
    pub artifact: Option<ArtifactPage>,
    pub chats: Vec<SideChat>,
    /// Every artifact's conversations, by its slug.
    pub artifact_chats: HashMap<String, Chats>,
}

/// An artifact to open, at [version] (None: its latest, whichever that comes to be).
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub slug: String,
    pub version: Option<i64>,
    pub conversation: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SideChat {
    pub session: String,
    pub title: String,
    pub linked: bool,
}

impl SideChat {
    /// Those of [chats], its own then those linked, the newest first, titled as [listings] has them.
    pub(super) fn list(chats: &Chats, listings: &[Listing]) -> Vec<SideChat> {
        let own = chats.owned.iter().rev().map(|session| (session, false));
        own.chain(chats.linked.iter().rev().map(|session| (session, true))).map(|(session, linked)| {
            let title = listings.iter().find(|listing| listing.session == *session).map(|listing| listing.title.clone());
            SideChat { session: session.clone(), title: title.filter(|title| !title.is_empty()).unwrap_or_else(|| NEW_CONVERSATION.into()), linked }
        }).collect()
    }
}

/// An artifact open in the main pane.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtifactPage {
    pub slug: String,
    pub title: String,
    pub subtitle: String,
    pub body: json_blocks::Layout,
    pub data: json_blocks::Definitions,
    pub version: i64,
    /// Those kept, the newest first.
    pub versions: Vec<i64>,
}

impl ArtifactPage {
    /// The page [opening] is of, of [artifacts], if it's there: its latest version if the one asked for is gone.
    pub(super) fn of(artifacts: &Artifacts, opening: &Opening) -> Option<ArtifactPage> {
        let latest = artifacts.get(&opening.slug)?;
        let older = opening.version.filter(|version| *version != latest.version).and_then(|version| artifacts.revision(&opening.slug, version));
        let (title, subtitle, body, data, version) = match older {
            Some(older) => (older.title, older.subtitle, older.body, older.data, older.version),
            None => (latest.title, latest.subtitle, latest.body, latest.data, latest.version),
        };
        let body = json_blocks::Layout::new(json_blocks::saved::updated(body));
        let data = json_blocks::Definitions::read(&data, &body).inspect_err(|why| log::warn!("Can't read the data of the artifact {}: {why}", opening.slug)).ok()?;
        Some(ArtifactPage { slug: latest.slug, title, subtitle, body, data, version, versions: latest.versions })
    }

    pub fn latest(&self) -> bool {
        self.versions.first() == Some(&self.version)
    }
}

/// The conversation open in the chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub session: String,
    pub title: String,
    /// When it started.
    pub first_at: f64,
    /// Its latest exchanges, or those of the span asked for.
    pub page: Page,
}

/// Of a conversation's exchanges, those the chat has read: from the exchange [from], to the exchange
/// [to] or, without one, its latest.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub session: String,
    pub from: i64,
    pub to: Option<i64>,
}

/// How a conversation's first exchange is read, only as much of it as is needed: what the user said,
/// or its reply and details.
pub struct First<'a> {
    pub said: &'a dyn Fn(&str) -> Option<String>,
    pub reply: &'a dyn Fn(&str) -> Option<(String, String)>,
}

/// The [View] of the [conversations] summarized (their first exchanges read with [first], only as
/// needed) and [tasks], [current] open (its [page]), [viewing] the task opened in the sidebar.
#[allow(clippy::too_many_arguments)]
pub(super) fn gather(conversations: &[Summary], first: &First, page: Option<Page>, tasks: Vec<Task>, subtasks: &Subtasks,
          current: Option<String>, viewing: Option<&str>, context: Option<Context>, worker: Option<Worker>) -> View {
    let name = |summary: &Summary| match tasks.iter().find(|task| task.runs.contains(&summary.session)) {
        Some(task) => task_title(&task.name),
        None => crate::ui::chat::title(&summary.title, || (first.said)(&summary.session)),
    };
    let started = |runs: &[String]| crate::agents::team::started_from(runs, &subtasks.parents);
    let started_at = |session: &str| conversations.iter().find(|c| c.session == session).map_or(0.0, |c| c.first_at);
    let conversation = current.as_deref().and_then(|current| conversations.iter().find(|c| c.session == current)).zip(page)
        .map(|(summary, page)| Opened { session: summary.session.clone(), title: name(summary), first_at: summary.first_at, page });
    let run_task = current.as_deref()
        .and_then(|current| tasks.iter().find(|task| task.runs.iter().chain(&started(&task.runs)).any(|run| run == current)))
        .map(|task| task.name.clone());
    let task = match current.as_deref() {
        Some(_) => None,
        None => viewing.and_then(|viewing| tasks.iter().find(|task| task.name == viewing)).cloned(),
    };
    let task_runs = task.as_ref().map(|task| {
        task.runs.iter().rev().map(|session| {
            let mut subtasks: Vec<SubtaskRun> = started(std::slice::from_ref(session)).into_iter().map(|started| SubtaskRun {
                agent: subtasks.agents.get(&started).cloned(),
                title: conversations.iter().find(|c| c.session == started).map(name).unwrap_or_default(),
                time: started_at(&started),
                session: started,
            }).collect();
            subtasks.sort_by(|a, b| b.time.total_cmp(&a.time));
            match conversations.iter().find(|c| c.session == *session) {
                Some(c) => TaskRun {
                    session: session.clone(),
                    time: c.first_at,
                    finished: c.first_answered,
                    preview: if c.first_answered { (first.reply)(session).map(|(reply, details)| run_preview(&reply, &details)).unwrap_or_default() } else { String::new() },
                    subtasks,
                },
                None => TaskRun { session: session.clone(), time: 0.0, finished: false, preview: String::new(), subtasks },
            }
        }).collect()
    }).unwrap_or_default();
    let of_tasks: HashSet<String> = tasks.iter().flat_map(|task| task.runs.iter().cloned().chain(started(&task.runs))).collect();
    let listings = nest(conversations, subtasks, &name, &|session| if of_tasks.contains(session) { Kind::TaskRun } else { Kind::Own });
    let tasks: Vec<TaskListing> = tasks.into_iter().map(|task| {
        let last = task.runs.iter()
            .filter_map(|run| conversations.iter().find(|c| c.session == *run))
            .filter(|c| c.first_answered)
            .map(|c| c.first_at)
            .max_by(f64::total_cmp);
        let subtasks = started(&task.runs);
        TaskListing { task, last, subtasks }
    }).collect();
    let rows = conversation.as_ref().map(|c| {
        let now = gtk::glib::DateTime::now_local().expect("the time now");
        crate::ui::chat::tagged(&c.page.entries, c.page.earlier, &now)
    }).unwrap_or_default();
    View {
        current, listings, tasks, conversation, rows, task, task_runs, run_task, context, worker,
        artifacts: Vec::new(), artifact: None, chats: Vec::new(), artifact_chats: HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_collapses_the_first_nonempty_line_and_truncates_by_character() {
        assert_eq!(run_preview("\n  first   line\nsecond", ""), "first line");
        let long = "é".repeat(RUN_PREVIEW_CHARS + 1);
        assert_eq!(run_preview(&long, ""), format!("{}…", "é".repeat(RUN_PREVIEW_CHARS - 1)));
    }

    // CHAT-19
    #[test]
    fn subtasks_are_grouped_under_the_conversations_that_started_them() {
        let conversations = [
            replied_at("task-b", 4.0, "", ""),
            replied_at("chat-2", 3.0, "", ""),
            replied_at("task-a", 2.0, "", ""),
            replied_at("plain", 1.5, "", ""),
            replied_at("chat-1", 1.0, "", ""),
            replied_at("orphan", 0.5, "", ""),
        ];
        let subtasks = started(&[("task-a", "saambha-code", "chat-1"), ("task-b", "saambha-test", "chat-1"), ("plain", "", "chat-1"),
                                 ("orphan", "saambha-audit", "gone")]);

        let summaries: Vec<Summary> = conversations.iter().map(|(summary, _)| summary.clone()).collect();
        let listed = nest(&summaries, &subtasks, &|summary| summary.session.clone(), &|_| Kind::Own);

        let shown: Vec<_> = listed.iter()
            .map(|l| (l.session.as_str(), l.agent.as_deref(), l.subtasks.iter().map(|a| (a.session.as_str(), a.agent.as_deref())).collect::<Vec<_>>()))
            .collect();
        assert_eq!(shown, [
            ("chat-2", None, vec![]),
            ("chat-1", None, vec![("task-b", Some("saambha-test")), ("task-a", Some("saambha-code")), ("plain", None)]),
            ("orphan", Some("saambha-audit"), vec![]), // its parent isn't listed (a scheduled task's, say)
        ]);
    }

    fn task(name: &str, runs: &[&str]) -> Task {
        Task { name: name.into(), on: Some(true), runs: runs.iter().map(|s| (*s).into()).collect(), running: false, about: Default::default() }
    }

    /// A conversation of one exchange at [time], its summary and the exchange.
    fn replied_at(session: &str, time: f64, reply: &str, details: &str) -> (Summary, crate::history::Entry) {
        let summary = Summary { session: session.into(), title: String::new(), first_at: time, last_at: time, first_answered: !reply.is_empty() || !details.is_empty() };
        (summary, crate::history::Entry::exchange(time, "", reply, details, session))
    }

    /// The view gather() makes of [conversations], [current] open.
    fn see(conversations: &[(Summary, crate::history::Entry)], tasks: Vec<Task>, subtasks: &Subtasks, current: Option<String>, viewing: Option<&str>) -> View {
        let summaries: Vec<Summary> = conversations.iter().map(|(summary, _)| summary.clone()).collect();
        let entry = |session: &str| conversations.iter().find(|(summary, _)| summary.session == session).map(|(_, entry)| entry.clone());
        let page = current.as_deref().and_then(entry).map(|entry| Page { entries: vec![entry], earlier: None, later: false });
        let first = First { said: &|session| entry(session).map(|e| e.said), reply: &|session| entry(session).map(|e| (e.reply, e.details)) };
        gather(&summaries, &first, page, tasks, subtasks, current, viewing, None, None)
    }

    // CHAT-12, TASK-3, TASK-4
    #[test]
    fn a_view_tells_task_runs_from_conversations_and_tracks_latest_finished_run() {
        let conversations = [
            replied_at("chat", 3.0, "hi", ""),
            replied_at("news-2", 2.0, "", ""), // still running
            replied_at("news-1", 1.0, "Two headlines.", ""),
        ];
        let tasks = vec![task("news", &["news-1", "news-2"]), task("idle", &[])];

        let view = see(&conversations, tasks, &Default::default(), None, Some("news"));

        let listed: Vec<_> = view.listings.iter().map(|l| (l.session.as_str(), l.title.as_str(), l.kind)).collect();
        assert_eq!(listed, [("chat", "", Kind::Own), ("news-2", "News", Kind::TaskRun), ("news-1", "News", Kind::TaskRun)]);
        let lasts: Vec<(&str, Option<f64>)> = view.tasks.iter().map(|listed| (listed.task.name.as_str(), listed.last)).collect();
        assert_eq!(lasts, [("news", Some(1.0)), ("idle", None)]);
        assert_eq!(view.task.map(|t| t.name).as_deref(), Some("news"));
        assert_eq!(view.task_runs, [
            TaskRun { session: "news-2".into(), time: 2.0, finished: false, preview: String::new(), subtasks: Vec::new() },
            TaskRun { session: "news-1".into(), time: 1.0, finished: true, preview: "Two headlines.".into(), subtasks: Vec::new() },
        ]);
    }

    #[test]
    fn opening_a_task_run_shows_its_conversation_and_names_its_task() {
        let details = serde_json::json!({"type": "text", "text": "Found 3 roles.\nMore below."}).to_string();
        let conversations = [replied_at("jobs-1", 10.0, "", &details)];
        let tasks = vec![task("job-search", &["jobs-1"])];

        assert_eq!(run_preview(&conversations[0].1.reply, &conversations[0].1.details), "Found 3 roles.");

        let view = see(&conversations, tasks, &Default::default(), Some("jobs-1".into()), None);

        let listed: Vec<_> = view.listings.iter().map(|l| (l.session.as_str(), l.title.as_str(), l.kind)).collect();
        assert_eq!(listed, [("jobs-1", "Job search", Kind::TaskRun)]);
        assert!(view.task.is_none());
        assert_eq!(view.conversation.map(|c| c.session).as_deref(), Some("jobs-1"));
        assert_eq!(view.run_task.as_deref(), Some("job-search"));
    }

    #[test]
    fn a_task_viewed_shows_only_while_no_conversation_is_open() {
        let tasks = || vec![task("idle", &[])];

        let viewed = see(&[], tasks(), &Default::default(), None, Some("idle"));
        let sent = see(&[replied_at("chat", 1.0, "hi", "")], tasks(), &Default::default(), Some("chat".into()), Some("idle"));

        assert_eq!(viewed.task.map(|t| t.name).as_deref(), Some("idle"));
        assert!(sent.task.is_none());
    }

    /// Subtasks, each as its conversation, its agent ("" for a plain one) and its parent.
    fn started(by: &[(&str, &str, &str)]) -> Subtasks {
        Subtasks {
            parents: by.iter().map(|(task, _, parent)| (task.to_string(), parent.to_string())).collect(),
            agents: by.iter().filter(|(_, agent, _)| !agent.is_empty()).map(|(task, agent, _)| (task.to_string(), agent.to_string())).collect(),
        }
    }

    // TASK-4, TASK-5
    #[test]
    fn subtasks_started_by_a_run_are_nested_under_it() {
        let conversations = [
            replied_at("chat", 9.0, "hi", ""),
            replied_at("own", 8.0, "", ""),
            replied_at("deeper", 7.0, "", ""),
            replied_at("later", 6.0, "", ""),
            replied_at("earlier", 5.0, "", ""),
            replied_at("news-2", 2.0, "", ""),
            replied_at("news-1", 1.0, "Two headlines.", ""),
        ];
        let agents = started(&[("later", "", "news-1"), ("earlier", "saambha-code", "news-1"),
                               ("deeper", "saambha-audit", "earlier"), ("own", "saambha-code", "chat")]);

        let view = see(&conversations, vec![task("news", &["news-1", "news-2"])], &agents, None, Some("news"));

        let listed: Vec<(&str, Vec<&str>)> = view.listings.iter()
            .map(|l| (l.session.as_str(), l.subtasks.iter().map(|a| a.session.as_str()).collect()))
            .collect();
        assert_eq!(listed, [("chat", vec!["own"]), ("news-2", vec![]), ("news-1", vec!["deeper", "later", "earlier"])]);
        assert_eq!(view.tasks[0].subtasks, ["deeper", "earlier", "later"]);
        let nested: Vec<Vec<(&str, Option<&str>)>> = view.task_runs.iter()
            .map(|run| run.subtasks.iter().map(|a| (a.session.as_str(), a.agent.as_deref())).collect()).collect();
        assert_eq!(nested, [vec![], vec![("deeper", Some("saambha-audit")), ("later", None), ("earlier", Some("saambha-code"))]]);
    }

    // TASK-5
    #[test]
    fn opening_a_subtask_started_by_a_run_names_the_task() {
        let conversations = [replied_at("apply", 2.0, "", ""), replied_at("jobs-1", 1.0, "", "")];
        let agents = started(&[("apply", "", "jobs-1")]);

        let view = see(&conversations, vec![task("job-search", &["jobs-1"])], &agents, Some("apply".into()), None);

        assert_eq!(view.run_task.as_deref(), Some("job-search"));
        assert_eq!(view.conversation.map(|c| c.session).as_deref(), Some("apply"));
    }
}
