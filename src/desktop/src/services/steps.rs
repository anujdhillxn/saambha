use std::sync::{Arc, Mutex};

use crate::agent::{Event, ToolUse, Usage};
use crate::history::{Point, Took};
use crate::status::{Status, Step};

#[derive(Default)]
struct Activity {
    rows: Vec<Step>,
    streaming_note: bool,
}

fn prose(text: &str) -> bool {
    let text = text.trim_start();
    !text.starts_with('{') && ["```", "~~~"].iter().all(|fence| !fence.starts_with(text) && !text.starts_with(fence))
}

pub(super) struct StepTracker {
    /// Where they're shown, unless the run isn't.
    status: Option<Arc<Status>>,
    conversation: String,
    pub(super) stream: tokio::sync::watch::Sender<String>,
    steps: Mutex<Activity>,
    usage: Mutex<Option<Usage>>,
    /// Where the harness's session is with its last reply in it.
    point: Mutex<Option<String>>,
}

impl StepTracker {
    pub(super) fn new(status: Arc<Status>, conversation: &str) -> Self {
        Self { status: Some(status), ..Self::unshown(conversation) }
    }

    /// For a run the dot and the chat don't show.
    pub(super) fn unshown(conversation: &str) -> Self {
        Self {
            stream: tokio::sync::watch::Sender::new(String::new()),
            status: None, conversation: conversation.into(), steps: Mutex::default(), usage: Mutex::default(), point: Mutex::default(),
        }
    }

    pub(super) fn on_event(&self, event: Event) {
        let mut activity = self.steps.lock().unwrap();
        let Activity { rows: steps, streaming_note } = &mut *activity;
        // A step is done once the agent moves on: to its next step, or to saying something.
        let mut move_on = || if let Some(last) = steps.last_mut() { last.done = true };
        match event {
            Event::Point(point) => { self.point.lock().unwrap().replace(point); }
            Event::Usage(usage) => {
                let mut total = self.usage.lock().unwrap();
                match total.as_mut() {
                    Some(existing) => *existing += usage,
                    None => *total = Some(usage),
                }
            }
            Event::Delta { start, text } => {
                if self.status.is_none() { return; }
                if start {
                    move_on();
                    *streaming_note = false;
                    self.show(|status| status.set_task(&self.conversation, "Thinking"));
                }
                self.stream.send_modify(|buffer| {
                    if start { buffer.clear(); }
                    buffer.push_str(&text);
                });
                let buffer = self.stream.borrow();
                if *streaming_note {
                    steps.last_mut().unwrap().what.push_str(&text);
                } else if prose(&buffer) {
                    steps.push(Step { note: true, command: None, what: buffer.trim_start().into(), done: true });
                    *streaming_note = true;
                } else if !start {
                    return;
                }
            }
            Event::Text(text) => {
                log::info!("STREAM text: {text:?}");
                move_on();
                if self.status.is_some() && prose(&text) && !*streaming_note {
                    steps.push(Step { note: true, command: None, what: text, done: true });
                }
                *streaming_note = false;
                self.show(|status| status.set_task(&self.conversation, "Thinking"));
            }
            Event::ToolUse(ToolUse { what, command }) => {
                log::info!("STREAM tool: {what}");
                move_on();
                self.show(|status| status.set_task(&self.conversation, &format!("Running {what}")));
                *streaming_note = false;
                self.stream.send_replace(String::new()); // else a redraw still due brings the draft back
                self.show(|status| status.draft(&self.conversation, None));
                steps.push(Step { note: false, what, command, done: false });
            }
        }
        self.show(|status| status.set_steps(&self.conversation, steps.clone()));
    }

    fn show(&self, what: impl FnOnce(&Status)) {
        if let Some(status) = &self.status {
            what(status);
        }
    }

    /// The agent is asked, again if it was before: where its last reply ended isn't where this one does.
    pub(super) fn asked(&self) {
        self.point.lock().unwrap().take();
    }

    /// What the run in [harness] took, to keep with the reply.
    pub(super) fn taken(self, harness: &str) -> Took {
        Took {
            steps: self.steps.into_inner().unwrap().rows.into_iter().filter(|step| !step.note).map(|step| ToolUse { what: step.what, command: step.command }).collect(),
            usage: self.usage.into_inner().unwrap(),
            point: self.point.into_inner().unwrap().map(|at| Point { harness: harness.into(), at }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // CHAT-34
    #[test]
    fn bracketed_prose_is_a_note() {
        assert!(prose("[Update] Checking files"));
    }

    // CHAT-34
    #[test]
    fn notes_stream_in_place_between_tools_but_only_tools_are_kept() {
        let status = Arc::new(Status::new());
        let tracker = StepTracker::new(status.clone(), "c1");
        let rows = || status.activity().work_in("c1").unwrap().steps.clone();
        let delta = |start, text: &str| tracker.on_event(Event::Delta { start, text: text.into() });
        delta(true, "  ");
        assert!(rows().is_empty());
        delta(false, "Checking");
        assert_eq!(rows()[0].what, "Checking");
        delta(false, " files");
        tracker.on_event(Event::Text("Checking files".into()));
        tracker.on_event(Event::ToolUse("read".into()));
        tracker.on_event(Event::Text("Found it".into()));
        tracker.on_event(Event::ToolUse("edit".into()));
        for document in ["  {", "  ```json", "~~~json"] {
            delta(true, &document[..1]);
            delta(false, &document[1..]);
            tracker.on_event(Event::Text(document.into()));
        }
        assert_eq!(rows().iter().map(|s| (s.what.as_str(), s.note)).collect::<Vec<_>>(),
            [("Checking files", true), ("read", false), ("Found it", true), ("edit", false)]);
        assert_eq!(tracker.taken("claude").steps, ["read".into(), "edit".into()]);
        status.done("c1");
        assert!(status.activity().work_in("c1").is_none());
    }

    // CHAT-5, CHAT-44
    #[test]
    fn a_step_shows_and_is_kept_with_its_whole_command() {
        let status = Arc::new(Status::new());
        let tracker = StepTracker::new(status.clone(), "c1");
        let command = Some("make\nmake install".to_string());
        tracker.on_event(Event::ToolUse(ToolUse { what: "Bash: Build".into(), command: command.clone() }));
        assert_eq!(status.activity().work_in("c1").unwrap().steps, [Step { note: false, what: "Bash: Build".into(), command: command.clone(), done: false }]);
        assert_eq!(tracker.taken("claude").steps, [ToolUse { what: "Bash: Build".into(), command }]);
    }

    // CHAT-33
    #[test]
    fn a_tool_call_clears_the_live_draft_and_what_it_was_drawn_from() {
        let status = Arc::new(Status::new());
        let tracker = StepTracker::new(status.clone(), "c1");
        tracker.on_event(Event::Delta { start: true, text: r#"{"say":"Looking"#.into() });
        status.draft("c1", Some(json_blocks::Component::Text { text: "Looking".into() }));
        assert!(status.activity().drafts.contains_key("c1"));

        tracker.on_event(Event::ToolUse("read".into()));

        assert!(status.activity().drafts.is_empty());
        assert!(tracker.stream.borrow().is_empty());
    }

    #[test]
    fn step_tracker_accumulates_usage_across_attempts() {
        let status = Arc::new(Status::new());
        let tracker = StepTracker::new(status, "c1");
        tracker.on_event(Event::ToolUse("bash: cargo test".into()));
        tracker.on_event(Event::Usage(Usage {
            cost_usd: 0.10, seconds: 120.0, turns: 5,
            input_tokens: 1000, output_tokens: 200, cache_read_tokens: 5000, cache_write_tokens: 300,
        }));
        tracker.on_event(Event::Usage(Usage {
            cost_usd: 0.02, seconds: 12.8, turns: 1,
            input_tokens: 200, output_tokens: 50, cache_read_tokens: 4000, cache_write_tokens: 100,
        }));
        tracker.on_event(Event::Point("p1".into()));
        let Took { steps, usage, point } = tracker.taken("claude");
        assert_eq!(point, Some(Point { harness: "claude".into(), at: "p1".into() }));
        assert_eq!(steps, ["bash: cargo test".into()]);
        let usage = usage.expect("accumulated usage");
        assert!((usage.cost_usd - 0.12).abs() < 1e-9);
        assert!((usage.seconds - 132.8).abs() < 1e-9);
        assert_eq!(usage.turns, 6);
        assert_eq!(usage.input_tokens, 1200);
        assert_eq!(usage.output_tokens, 250);
        assert_eq!(usage.cache_read_tokens, 9000);
        assert_eq!(usage.cache_write_tokens, 400);
    }
}
