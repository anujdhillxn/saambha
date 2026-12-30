//! The panel snapshot assembled from conversation and task data.

use std::collections::HashMap;

use crate::agent::Context;
use crate::agents::team::Worker;
use crate::artifact_chats::Chats;
use crate::artifacts::{Artifacts, Listed};
use crate::history::Page;
use crate::listings::{Listing, Overview, SideChat, TaskListing, TaskRun};
use crate::tasks::Task;

/// What the panel shows, at one moment.
pub struct View {
    /// The conversation open, the one beside the artifact if one is (None for New conversation or a task's view).
    pub current: Option<String>,
    /// Every conversation, of any kind, the latest first.
    pub listings: Vec<Listing>,
    pub tasks: Vec<TaskListing>,
    /// The open conversation, and its page's rows ready to build (formatted off the main loop), each
    /// with its exchange.
    pub conversation: Option<Opened>,
    pub rows: Vec<(i64, crate::ui::chat::Row)>,
    /// Whether its messages can be branched from: it's one with a row menu.
    pub branchable: bool,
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

/// The [View] of [overview], [current] open (its [page]), [viewing] the task opened in the sidebar.
pub(super) fn gather(overview: &Overview, page: Option<Page>, current: Option<String>, viewing: Option<&str>, context: Option<Context>, worker: Option<Worker>) -> View {
    let conversation = current.as_deref().and_then(|current| overview.summary(current)).zip(page)
        .map(|(summary, page)| Opened { session: summary.session.clone(), title: overview.title(summary), first_at: summary.first_at, page });
    let task = match current {
        Some(_) => None,
        None => viewing.and_then(|viewing| overview.tasks.iter().find(|task| task.name == viewing)).cloned(),
    };
    let rows = conversation.as_ref().map(|c| {
        let now = gtk::glib::DateTime::now_local().expect("the time now");
        crate::ui::chat::tagged(&c.page.entries, c.page.earlier, &now)
    }).unwrap_or_default();
    View {
        listings: overview.listings(),
        tasks: overview.task_listings(),
        branchable: current.as_deref().is_some_and(|current| overview.is_own(current)),
        run_task: current.as_deref().and_then(|current| overview.task_of(current)).map(|task| task.name.clone()),
        task_runs: task.as_ref().map(|task| overview.runs(task)).unwrap_or_default(),
        artifact_chats: overview.chats.clone(),
        current, conversation, rows, task, context, worker, artifacts: Vec::new(), artifact: None, chats: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Entry;
    use crate::listings::Kind;
    use crate::listings::tests::{overview, started, task};

    /// The view gather() makes of [overview], [current] open.
    fn see(overview: Overview, current: Option<&str>, viewing: Option<&str>) -> View {
        let page = current.map(|current| Page { entries: vec![Entry::exchange(1.0, "", "", "", current)], earlier: None, later: false });
        gather(&overview, page, current.map(String::from), viewing, None, None)
    }

    // CHAT-12, TASK-3
    #[test]
    fn opening_a_task_run_shows_its_conversation_and_names_its_task() {
        let view = see(overview(&[("jobs-1", 10.0, "")], vec![task("job-search", &["jobs-1"])], Default::default()), Some("jobs-1"), None);

        let listed: Vec<_> = view.listings.iter().map(|l| (l.session.as_str(), l.title.as_str(), l.kind)).collect();
        assert_eq!(listed, [("jobs-1", "Job search", Kind::TaskRun)]);
        assert!(view.task.is_none());
        assert_eq!(view.conversation.map(|c| c.session).as_deref(), Some("jobs-1"));
        assert_eq!(view.run_task.as_deref(), Some("job-search"));
    }

    #[test]
    fn a_task_viewed_shows_with_its_runs_only_while_no_conversation_is_open() {
        let conversations = [("chat", 1.0, "hi"), ("news-1", 0.5, "")];
        let with = || overview(&conversations, vec![task("news", &["news-1"])], Default::default());

        let (viewed, sent) = (see(with(), None, Some("news")), see(with(), Some("chat"), Some("news")));

        assert_eq!((viewed.task.map(|t| t.name).as_deref(), viewed.task_runs.len()), (Some("news"), 1));
        assert!(sent.task.is_none() && sent.task_runs.is_empty());
    }

    // TASK-5
    #[test]
    fn opening_a_subtask_started_by_a_run_names_the_task() {
        let conversations = [("apply", 2.0, ""), ("jobs-1", 1.0, "")];

        let view = see(overview(&conversations, vec![task("job-search", &["jobs-1"])], started(&[("apply", "", "jobs-1")])), Some("apply"), None);

        assert_eq!(view.run_task.as_deref(), Some("job-search"));
        assert_eq!(view.conversation.map(|c| c.session).as_deref(), Some("apply"));
    }
}
