//! What the named agents work on, each task in a conversation of its own.

use std::sync::Arc;

use crate::agent::reply::{self, Reply};
use crate::agent::{Answer, Options};
use crate::runs::{Outcome, Run};
use super::steps::StepTracker;
use super::{How, Services, Source, unsteerable};

impl Services {
    /// [run], the agent [name]'s of [text], put to it as [asked], in its [conversation]: its reply, and what
    /// it changed, handed back.
    pub(super) async fn run_agent(self: &Arc<Self>, name: &str, conversation: &str, text: &str, asked: &str, how: &How, run: Run) -> Outcome {
        log::info!("AGENT {name} in {conversation}: {text:?}");
        // Held as the conversation can be deleted, with its task, while it runs.
        let Some(task) = self.team.task(conversation) else { return reply::error("the conversation was deleted").into() };
        let exchange = if how.options.ephemeral { None } else { Some(self.agent_asked(conversation, text, how.source).await) };
        run.kept();
        let steps = if how.ui {
            self.status.set_task(conversation, "Working");
            StepTracker::new(self.status.clone(), conversation)
        } else {
            StepTracker::unshown(conversation)
        };
        let (reply, exchange) = match self.team.assistant(conversation) {
            Ok(agent) => {
                run.set_unsteerable(unsteerable(&*agent));
                self.steered(conversation, &run, exchange, async {
                    // Its session is kept even if the history isn't: its workspace is, to be carried on in.
                    match self.ask(&*agent, conversation, asked, &Options::default(), &steps, &run).await {
                        Answer::Agent(text) | Answer::Saambha(text) => reply::plain(&text),
                        Answer::Error(why) => reply::error(&why),
                    }
                }).await
            }
            Err(why) => (Reply { error: Some(why.clone()), ..reply::plain(&format!("blocked: it couldn't start: {why}")) }, exchange),
        };
        let took = steps.taken(&self.team.worker(conversation).and_then(|worker| worker.runs).map(|(harness, _)| harness).unwrap_or_default());
        self.answer_in(conversation, exchange, reply.clone(), took).await;
        if how.ui {
            self.status.set_steps(conversation, Vec::new());
            self.status.set_task(conversation, "Handing back");
        }
        let summary: String = text.lines().next().unwrap_or_default().chars().take(72).collect();
        let (me, from, message) = (self.clone(), conversation.to_string(), format!("{name}: {summary}"));
        let handed = tokio::task::spawn_blocking(move || me.team.hand_back(&task, &from, &message)).await.unwrap_or_else(|why| Err(why.to_string()));
        let outcome = Outcome { reply, handed };
        let speak = run.answer(&outcome) || how.speak;
        drop(run);
        if how.ui {
            self.status.done(conversation);
        }
        if speak && !outcome.reply.summary.is_empty() {
            self.speaker.speak(&outcome.reply.summary);
        }
        outcome
    }

    /// Keeps [text], from [source], in the history of an agent's [conversation]: its exchange.
    async fn agent_asked(self: &Arc<Self>, conversation: &str, text: &str, source: Source) -> i64 {
        let started = self.started(conversation).await;
        let exchange = self.ask_in(conversation, text, source.automatic()).await;
        if !started && source != Source::Task {
            self.title(conversation, text);
        }
        exchange
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use axum::http::{Method, StatusCode};
    use serde_json::{Value, json};

    use crate::agents::team::tests::make_repo;
    use crate::server::api::tests::{call, local};
    use crate::services::Source;
    use crate::services::fakes::{World, run_task, soon, start, subtask, title_with, titles, world};
    use crate::status::{State, Step};

    // CHAT-39
    #[tokio::test]
    async fn an_agents_task_can_be_steered() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        w.agent.holding.store(true, std::sync::atomic::Ordering::SeqCst);
        let task = subtask(&w, "parent", "Turn strangers away", Some("saambha-code")).await;
        soon(|| !w.agent.asked.lock().unwrap().is_empty()).await;
        let (services, conversation) = (w.services.clone(), task.clone());
        let typed = tokio::spawn(async move { services.run_in_shown(Some(&conversation), "but not friends", Source::Typed).await });
        soon(|| !w.services.status.activity().waiting.is_empty()).await;

        w.services.runs.steer(w.services.status.activity().waiting[0].id).unwrap();
        w.agent.hold.notify_one();

        let reply = typed.await.unwrap().summary;
        assert!(reply.contains("Turn strangers away\\n\\nbut not friends"), "{reply}");
        let entries = w.services.history.entries();
        let of_task: Vec<_> = entries.iter().filter(|e| e.session == task).map(|e| (e.said.as_str(), e.reply.as_str())).collect();
        assert_eq!(of_task, [("Turn strangers away", ""), ("but not friends", reply.as_str())]);
        assert_eq!(w.agent.asked.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_agents_task_shows_as_work_until_its_changes_are_handed_back() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        let mut activity = w.services.status.subscribe();
        let shown = tokio::spawn(async move {
            let mut shown = Vec::new();
            while activity.changed().await.is_ok() {
                let look = activity.borrow_and_update().look();
                if look.0 == State::Ready && shown.is_empty() {
                    continue; // it hasn't started
                }
                shown.push(look.clone());
                if look.0 == State::Ready {
                    return shown;
                }
            }
            shown
        });

        subtask(&w, "parent", "Turn strangers away", Some("saambha-code")).await;

        let shown = shown.await.unwrap();
        let handing_back = shown.iter().position(|look| *look == (State::Working, "Handing back".into()));
        assert!(handing_back.is_some_and(|at| shown[at + 1].0 == State::Ready), "{shown:?}");
    }

    #[tokio::test]
    async fn an_agents_steps_show_as_it_works_and_stay_with_its_reply() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));

        let task = subtask(&w, "parent", "Turn strangers away", Some("saambha-code")).await;

        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        assert_eq!(*w.agent.tasks.lock().unwrap(), [Some("Working".into()), Some("Running skill spotify".into())]);
        let running = Step { note: false, command: None, what: "skill spotify".into(), done: false };
        assert_eq!(*w.agent.steps.lock().unwrap(), [vec![running.clone()], vec![Step { done: true, ..running }, Step { note: true, command: None, what: "You said: Turn strangers away".into(), done: true }]]);
        let exchange = w.services.history.entries().into_iter().find(|e| e.session == task).unwrap();
        assert_eq!(exchange.steps, ["skill spotify".into()]);
    }

    #[tokio::test]
    async fn an_agents_task_is_titled_from_the_task_and_a_scheduled_tasks_conversation_is_not_asked_for_one() {
        let w = world();
        crate::agents::team::tests::make_repo(&w.dir.path().join("saambha"));
        title_with(&w, Ok("Turning strangers away"));

        let task = subtask(&w, "parent", "Turn strangers away", Some("saambha-code")).await;
        soon(|| !w.assistant.asked.lock().unwrap().is_empty()).await;
        run_task(&w.services, "job-search", "Run the job-search skill").await;

        let asked: Vec<String> = w.titles.asked.lock().unwrap().iter().map(|(_, messages)| messages[1]["content"].as_str().unwrap().into()).collect();
        assert!(asked.contains(&"Turn strangers away".to_string()), "{asked:?}");
        assert!(!asked.iter().any(|a| a.contains("job-search")), "{asked:?}");
        assert!(titles(&w, 2).await.contains(&(task, "Turning strangers away".to_string())));
    }

    /// Sends [request] to run while it waits: the status and the answer.
    async fn send(w: &World, request: Value) -> (StatusCode, Value) {
        call(w, Method::POST, "/commands", Some(request), local()).await
    }

    /// Has saambha-code change src/main.rs in [conversation]'s workspace.
    fn change(w: &World, conversation: &str) {
        std::fs::write(w.services.team.task(conversation).unwrap().workspace.dir.join("src/main.rs"), "// changed\n").unwrap();
    }

    fn agent_world() -> World {
        let w = world();
        make_repo(&w.dir.path().join("saambha"));
        w
    }

    // CMD-8, AGENT-15
    #[tokio::test]
    async fn an_agent_runs_standalone_and_is_carried_on_from_the_api_and_the_chat_alike() {
        let w = agent_world();
        w.services.resume("chat");
        *w.agent.reply.lock().unwrap() = Some("done: looked".into());

        let (status, first) = send(&w, json!({"text": " Look ", "agent": "saambha-code", "speak": "none"})).await;
        let conversation = first["conversation"].as_str().unwrap().to_string();
        assert_eq!((status, &first), (StatusCode::OK, &json!({"input": "Look", "text": "done: looked", "conversation": conversation, "branch": null, "files": []})));
        assert_eq!((w.services.subtasks.parent(&conversation), w.services.open.shown().as_deref()), (None, Some("chat")));

        change(&w, &conversation);
        let branch = format!("agents/saambha-code/{conversation}");
        let (_, second) = send(&w, json!({"text": "Go on", "conversation": conversation, "speak": "none"})).await;
        assert_eq!((&second["branch"], &second["files"], &second["conversation"]), (&json!(branch), &json!(["src/main.rs"]), &json!(conversation)));
        w.services.run_in_shown(Some(&conversation), "And more", Source::Typed).await;

        assert_eq!(*w.agent.asked.lock().unwrap(), ["Look", "Go on", "And more"]);
        assert_eq!(*w.agent.ran_in.lock().unwrap(), vec![conversation.clone(); 3]);
        assert!(w.assistant.asked.lock().unwrap().is_empty(), "nobody else is told");
        assert_eq!(w.services.history.page(&conversation, None, 9).entries.len(), 3);
    }

    // SUBTASK-5, AGENT-15
    #[tokio::test]
    async fn what_the_user_sends_an_agents_subtask_never_wakes_its_parent() {
        let w = agent_world();
        let task = subtask(&w, "parent", "Look", Some("saambha-code")).await;
        soon(|| w.assistant.asked.lock().unwrap().len() == 1).await;

        w.services.run_in_shown(Some(&task), "And more", Source::Typed).await;
        send(&w, json!({"text": "And yet more", "conversation": task})).await;

        assert_eq!(w.agent.asked.lock().unwrap().len(), 3);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(w.assistant.asked.lock().unwrap().len(), 1);
    }

    // CMD-8
    #[tokio::test]
    async fn an_agent_run_without_history_or_ui_shows_nowhere_and_still_hands_back() {
        let w = agent_world();
        w.agent.holding.store(true, Ordering::SeqCst);
        let started = start(&w, json!({"text": "Look", "agent": "saambha-code", "history": false, "ui": false, "speak": "none"})).await;
        let conversation = started["conversation"].as_str().unwrap();
        soon(|| !w.agent.asked.lock().unwrap().is_empty()).await;
        assert!(w.services.status.activity() == Default::default());

        change(&w, conversation);
        w.agent.hold.notify_one();

        let run = started["id"].as_str().unwrap();
        soon(|| w.services.commands.get(run).unwrap()["status"] == "done").await;
        assert_eq!(w.services.commands.get(run).unwrap()["result"]["files"], json!(["src/main.rs"]));
        assert!(w.services.history.entries().is_empty());
        assert!(w.titles.asked.lock().unwrap().is_empty());
    }

    // TASK-6
    #[tokio::test]
    async fn a_scheduled_task_can_be_run_by_an_agent() {
        let w = agent_world();

        let (status, reply) = send(&w, json!({"text": "Look", "task": "job-search", "agent": "saambha-code"})).await;

        let conversation = reply["conversation"].as_str().unwrap();
        assert_eq!((status, &reply["files"], w.services.tasks.runs("job-search")), (StatusCode::OK, &json!([]), vec![conversation.to_string()]));
        assert!(w.services.history.entries()[0].automatic);
        assert!(w.assistant.asked.lock().unwrap().is_empty() && w.titles.asked.lock().unwrap().is_empty());
        assert_eq!(w.services.delete_conversation(conversation), Err(crate::services::Undeletable::OfTask));
    }

    // CMD-3, CMD-8
    #[tokio::test]
    async fn an_agent_that_fails_fails_the_command() {
        let w = agent_world();
        *w.agent.error.lock().unwrap() = Some("claude exited with code 1".into());

        assert_eq!(send(&w, json!({"text": "Look", "agent": "saambha-code"})).await, (StatusCode::INTERNAL_SERVER_ERROR, json!({"detail": "claude exited with code 1"})));
    }

    // CMD-4
    #[tokio::test]
    async fn the_desktops_stop_stops_an_agents_run_but_not_a_subtasks() {
        let w = agent_world();
        w.agent.holding.store(true, Ordering::SeqCst);
        let alone = start(&w, json!({"text": "Alone", "agent": "saambha-code"})).await;
        let nested = start(&w, json!({"text": "Nested", "agent": "saambha-code", "parent": "p"})).await;
        soon(|| w.agent.asked.lock().unwrap().len() == 2).await;

        call(&w, Method::POST, "/stop", None, local()).await;

        soon(|| w.agent.dropped.load(Ordering::SeqCst) == 1).await;
        let status = |started: &Value| w.services.commands.get(started["id"].as_str().unwrap()).unwrap()["status"].clone();
        assert_eq!((status(&alone), status(&nested)), (json!("cancelled"), json!("running")));
    }

    // ART-16
    #[tokio::test]
    async fn an_agent_is_told_of_the_artifact_its_conversation_is_beside() {
        let w = agent_world();
        let (_, first) = send(&w, json!({"text": "Look", "agent": "saambha-code"})).await;
        let conversation = first["conversation"].as_str().unwrap();
        w.services.save_artifact(&w.services.draft_artifact("a", "A", "", json!({"type": "text", "text": "x"}), json!({})).unwrap()).unwrap();
        w.services.move_to_artifact(conversation, "a");

        w.services.run_in_shown(Some(conversation), "Change it", Source::Typed).await;

        let asked = w.agent.asked.lock().unwrap()[1].clone();
        assert!(asked.starts_with("[open artifact {") && asked.ends_with("Change it"), "{asked}");
    }
}
