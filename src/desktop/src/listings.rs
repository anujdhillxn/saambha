//! The conversations and scheduled tasks as the chat's sidebar and the API list them: which are of what, and
//! the subtasks nested under those that started them.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::artifact_chats::Chats;
use crate::history::Summary;
use crate::subtasks::started_from;
use crate::tasks::Task;

/// What one with no title yet is called.
pub const NEW_CONVERSATION: &str = "New conversation";

/// What a conversation is of: only the user's own are in the sidebar's Conversations by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Own,
    TaskRun,
    Artifact,
}

/// A conversation as the sidebar lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listing {
    pub session: String,
    pub kind: Kind,
    pub title: String,
    pub first_at: f64,
    /// When it last said something.
    pub last_at: f64,
    /// Whether its first exchange has a reply.
    pub first_answered: bool,
    /// The agent whose task it is, if it's one.
    pub agent: Option<String>,
    /// The scheduled task it's a run of, or a subtask of a run of.
    pub task: Option<String>,
    /// The artifact it's a conversation of, or a subtask of one of.
    pub artifact: Option<String>,
    /// Subtask conversations started from this one (and by those), newest first.
    pub subtasks: Vec<SubtaskRun>,
}

/// The subtasks, plain or an agent's, by their conversations.
#[derive(Default)]
pub struct Subtasks {
    /// Each one's parent.
    pub parents: HashMap<String, String>,
    /// The agent of each that's an agent's.
    pub agents: HashMap<String, String>,
}

/// One run of a scheduled task, for the task's view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubtaskRun {
    pub session: String,
    /// The agent it's handed to, if it's an agent's.
    pub agent: Option<String>,
    pub title: String,
    /// When it started.
    pub time: f64,
}

/// A scheduled task as the sidebar lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskListing {
    #[serde(flatten)]
    pub task: Task,
    /// When its latest finished run ran, if any.
    pub last: Option<f64>,
    /// The subtasks its runs started.
    pub subtasks: Vec<String>,
}

/// An artifact's conversation, as the chat beside it lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SideChat {
    pub session: String,
    pub title: String,
}

/// How a conversation's first exchange is read, only as much of it as is needed: what the user said,
/// or its reply and details.
pub struct First<'a> {
    pub said: Read<'a, String>,
    pub reply: Read<'a, (String, String)>,
}

type Read<'a, T> = Box<dyn Fn(&str) -> Option<T> + 'a>;

/// Every conversation and scheduled task, at one moment.
pub struct Overview<'a> {
    /// The latest first.
    pub conversations: Vec<Summary>,
    pub first: First<'a>,
    pub tasks: Vec<Task>,
    pub subtasks: Subtasks,
    /// Each artifact's conversations, by its slug.
    pub chats: HashMap<String, Chats>,
}

impl Overview<'_> {
    pub fn summary(&self, session: &str) -> Option<&Summary> {
        self.conversations.iter().find(|c| c.session == session)
    }

    /// Its task's name for a run of one, else its own title, or what the user said first ("" if they didn't).
    pub fn title(&self, summary: &Summary) -> String {
        match self.tasks.iter().find(|task| task.runs.contains(&summary.session)) {
            Some(task) => task_title(&task.name),
            None => crate::titles::shown(&summary.title, || (self.first.said)(&summary.session)),
        }
    }

    /// [session] and those it was started from, one from another.
    fn lineage<'a>(&'a self, session: &'a str) -> Vec<&'a str> {
        let mut line = vec![session];
        while let Some(parent) = self.subtasks.parents.get(line[line.len() - 1]).filter(|parent| !line.contains(&parent.as_str())) {
            line.push(parent);
        }
        line
    }

    /// The scheduled task [session] is a run of, or is a subtask of a run of, if any.
    pub fn task_of(&self, session: &str) -> Option<&Task> {
        self.lineage(session).into_iter().find_map(|session| self.tasks.iter().find(|task| task.runs.iter().any(|run| run == session)))
    }

    /// The artifact [session] is a conversation of, or is a subtask of one of, if any.
    fn artifact_of(&self, session: &str) -> Option<&String> {
        self.lineage(session).into_iter().find_map(|session| self.chats.iter().find(|(_, chats)| chats.owns(session)).map(|(slug, _)| slug))
    }

    /// Whether [session] stands on its own: no conversation it was started from, however far back, is listed.
    fn top_level(&self, session: &str) -> bool {
        self.lineage(session)[1..].iter().all(|ancestor| self.summary(ancestor).is_none())
    }

    /// The subtasks started from [session] (and by those), newest first.
    fn started_by(&self, session: &str) -> Vec<SubtaskRun> {
        let mut started: Vec<SubtaskRun> = started_from(&[session.into()], &self.subtasks.parents).into_iter().map(|session| {
            let summary = self.summary(&session);
            SubtaskRun {
                agent: self.subtasks.agents.get(&session).cloned(),
                title: summary.map(|summary| self.title(summary)).unwrap_or_default(),
                time: summary.map_or(0.0, |summary| summary.first_at),
                session,
            }
        }).collect();
        started.sort_by(|a, b| b.time.total_cmp(&a.time));
        started
    }

    /// [summary]'s conversation as it's listed, on its own or not.
    pub fn listing(&self, summary: &Summary) -> Listing {
        let session = &summary.session;
        let (task, artifact) = (self.task_of(session).map(|task| task.name.clone()), self.artifact_of(session).cloned());
        let mut subtasks = self.started_by(session);
        subtasks.retain(|subtask| self.summary(&subtask.session).is_some());
        Listing {
            session: session.clone(),
            kind: if artifact.is_some() { Kind::Artifact } else if task.is_some() { Kind::TaskRun } else { Kind::Own },
            title: self.title(summary),
            first_at: summary.first_at,
            last_at: summary.last_at,
            first_answered: summary.first_answered,
            agent: self.subtasks.agents.get(session).cloned(),
            task, artifact, subtasks,
        }
    }

    /// Every conversation, the latest first, each subtask under the conversation it was started from (newest
    /// first); one whose ancestors aren't listed stands on its own.
    pub fn listings(&self) -> Vec<Listing> {
        self.conversations.iter().filter(|c| self.top_level(&c.session)).map(|c| self.listing(c)).collect()
    }

    /// Whether [session] can be branched from, moved to an artifact and the like: one of the user's own, not nested.
    pub fn is_own(&self, session: &str) -> bool {
        self.summary(session).is_some() && self.top_level(session) && self.task_of(session).is_none() && self.artifact_of(session).is_none()
    }

    pub fn task_listings(&self) -> Vec<TaskListing> {
        self.tasks.iter().map(|task| {
            let finished = task.runs.iter().filter_map(|run| self.summary(run)).filter(|c| c.first_answered);
            TaskListing {
                task: task.clone(),
                last: finished.map(|c| c.first_at).max_by(f64::total_cmp),
                subtasks: started_from(&task.runs, &self.subtasks.parents),
            }
        }).collect()
    }

    /// The runs of [task], newest first.
    pub fn runs(&self, task: &Task) -> Vec<TaskRun> {
        task.runs.iter().rev().map(|session| {
            let summary = self.summary(session);
            let finished = summary.is_some_and(|summary| summary.first_answered);
            let reply = if finished { (self.first.reply)(session) } else { None };
            TaskRun {
                session: session.clone(),
                time: summary.map_or(0.0, |summary| summary.first_at),
                finished,
                preview: reply.map(|(reply, details)| run_preview(&reply, &details)).unwrap_or_default(),
                subtasks: self.started_by(session),
            }
        }).collect()
    }

    /// Those of [chats], the newest first.
    pub fn side_chats(&self, chats: &Chats) -> Vec<SideChat> {
        chats.owned.iter().rev().map(|session| {
            let title = self.summary(session).map(|summary| self.title(summary)).filter(|title| !title.is_empty());
            SideChat { session: session.clone(), title: title.unwrap_or_else(|| NEW_CONVERSATION.into()) }
        }).collect()
    }
}

/// A task's name as a title: "job-search" is "Job search".
pub fn task_title(name: &str) -> String {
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

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn preview_collapses_the_first_nonempty_line_and_truncates_by_character() {
        assert_eq!(run_preview("\n  first   line\nsecond", ""), "first line");
        let long = "é".repeat(RUN_PREVIEW_CHARS + 1);
        assert_eq!(run_preview(&long, ""), format!("{}…", "é".repeat(RUN_PREVIEW_CHARS - 1)));
        let details = serde_json::json!({"type": "text", "text": "Found 3 roles.\nMore below."}).to_string();
        assert_eq!(run_preview("", &details), "Found 3 roles.");
    }

    pub fn task(name: &str, runs: &[&str]) -> Task {
        Task { name: name.into(), on: Some(true), runs: runs.iter().map(|s| (*s).into()).collect(), running: false, about: Default::default(), plan: Default::default() }
    }

    /// Subtasks, each as its conversation, its agent ("" for a plain one) and its parent.
    pub fn started(by: &[(&str, &str, &str)]) -> Subtasks {
        Subtasks {
            parents: by.iter().map(|(task, _, parent)| (task.to_string(), parent.to_string())).collect(),
            agents: by.iter().filter(|(_, agent, _)| !agent.is_empty()).map(|(task, agent, _)| (task.to_string(), agent.to_string())).collect(),
        }
    }

    /// Conversations of one exchange each, at a time and with a reply, with [tasks] and [subtasks].
    pub fn overview<'a>(conversations: &'a [(&'a str, f64, &'a str)], tasks: Vec<Task>, subtasks: Subtasks) -> Overview<'a> {
        let summary = |(session, time, reply): &(&str, f64, &str)| Summary {
            session: session.to_string(), title: String::new(), first_at: *time, last_at: *time, first_answered: !reply.is_empty(),
        };
        let reply = |session: &str| conversations.iter().find(|(id, ..)| *id == session).map(|(_, _, reply)| (reply.to_string(), String::new()));
        Overview {
            conversations: conversations.iter().map(summary).collect(),
            first: First { said: Box::new(|_| None), reply: Box::new(reply) },
            tasks, subtasks, chats: HashMap::new(),
        }
    }

    // CHAT-19
    #[test]
    fn subtasks_are_grouped_under_the_conversations_that_started_them() {
        let conversations = [("task-b", 4.0, ""), ("chat-2", 3.0, ""), ("task-a", 2.0, ""), ("plain", 1.5, ""), ("chat-1", 1.0, ""), ("orphan", 0.5, "")];
        let subtasks = started(&[("task-a", "saambha-code", "chat-1"), ("task-b", "saambha-test", "chat-1"), ("plain", "", "chat-1"),
                                 ("orphan", "saambha-audit", "gone")]);

        let listed = overview(&conversations, vec![], subtasks).listings();

        let shown: Vec<_> = listed.iter()
            .map(|l| (l.session.as_str(), l.agent.as_deref(), l.subtasks.iter().map(|a| (a.session.as_str(), a.agent.as_deref())).collect::<Vec<_>>()))
            .collect();
        assert_eq!(shown, [
            ("chat-2", None, vec![]),
            ("chat-1", None, vec![("task-b", Some("saambha-test")), ("task-a", Some("saambha-code")), ("plain", None)]),
            ("orphan", Some("saambha-audit"), vec![]), // its parent isn't listed (a scheduled task's, say)
        ]);
    }

    // API-13, ART-14, TASK-4
    #[test]
    fn what_a_conversation_is_of_is_what_the_one_it_was_started_from_is_of() {
        let conversations = [("of-run", 6.0, ""), ("of-chat", 5.0, ""), ("mine", 4.0, ""), ("of-mine", 3.5, ""), ("run", 3.0, "")];
        // The artifact's conversation has nothing in it yet.
        let subtasks = started(&[("of-run", "", "run"), ("of-chat", "", "chat"), ("of-mine", "", "mine")]);
        let mut overview = overview(&conversations, vec![task("news", &["run"])], subtasks);
        overview.chats.insert("board".into(), Chats { owned: vec!["chat".into()], selected: "chat".into() });

        let of: Vec<_> = overview.listings().into_iter().map(|l| (l.session, l.kind, l.task, l.artifact)).collect();

        assert_eq!(of, [("of-chat".into(), Kind::Artifact, None, Some("board".into())), ("mine".into(), Kind::Own, None, None),
                        ("run".into(), Kind::TaskRun, Some("news".into()), None)]);
        assert_eq!(["mine", "of-mine", "run", "of-run", "of-chat", "nope"].map(|session| overview.is_own(session)), [true, false, false, false, false, false]);
        assert_eq!(overview.side_chats(&overview.chats["board"]), [SideChat { session: "chat".into(), title: NEW_CONVERSATION.into() }]);
    }

    // TASK-3, TASK-4, TASK-5
    #[test]
    fn a_tasks_runs_have_their_replies_and_the_subtasks_they_started() {
        let conversations = [("deeper", 7.0, ""), ("later", 6.0, ""), ("earlier", 5.0, ""), ("news-2", 2.0, ""), ("news-1", 1.0, "Two headlines.")];
        let subtasks = started(&[("later", "", "news-1"), ("earlier", "saambha-code", "news-1"), ("deeper", "saambha-audit", "earlier")]);
        let overview = overview(&conversations, vec![task("idle", &[]), task("news", &["news-1", "news-2"])], subtasks);

        let listed: Vec<_> = overview.task_listings().into_iter().map(|listed| (listed.task.name, listed.last, listed.subtasks)).collect();
        assert_eq!(listed, [("idle".to_string(), None, vec![]), ("news".into(), Some(1.0), vec!["deeper".into(), "earlier".into(), "later".into()])]);

        let runs = overview.runs(&overview.tasks[1]);
        let runs: Vec<_> = runs.iter().map(|run| (run.session.as_str(), run.time, run.finished, run.preview.as_str(),
            run.subtasks.iter().map(|a| (a.session.as_str(), a.agent.as_deref())).collect::<Vec<_>>())).collect();
        assert_eq!(runs, [("news-2", 2.0, false, "", vec![]),
                          ("news-1", 1.0, true, "Two headlines.", vec![("deeper", Some("saambha-audit")), ("later", None), ("earlier", Some("saambha-code"))])]);
    }
}
