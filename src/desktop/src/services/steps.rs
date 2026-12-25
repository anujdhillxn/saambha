use std::sync::{Arc, Mutex};

use crate::agent::{Event, Usage};
use crate::status::{Status, Step};

/// The steps an agent takes in a conversation as it works, shown as it takes them and kept with its reply.
pub(super) struct StepTracker {
    /// Where they're shown, unless the run isn't.
    status: Option<Arc<Status>>,
    conversation: String,
    pub(super) stream: tokio::sync::watch::Sender<String>,
    steps: Mutex<Vec<Step>>,
    usage: Mutex<Option<Usage>>,
}

impl StepTracker {
    pub(super) fn new(status: Arc<Status>, conversation: &str) -> Self {
        Self { status: Some(status), ..Self::unshown(conversation) }
    }

    /// For a run the dot and the chat don't show.
    pub(super) fn unshown(conversation: &str) -> Self {
        Self {
            stream: tokio::sync::watch::Sender::new(String::new()),
            status: None, conversation: conversation.into(), steps: Mutex::default(), usage: Mutex::default(),
        }
    }

    pub(super) fn on_event(&self, event: Event) {
        let mut steps = self.steps.lock().unwrap();
        // A step is done once the agent moves on: to its next step, or to saying something.
        let mut move_on = || if let Some(last) = steps.last_mut() { last.done = true };
        match event {
            Event::Usage(usage) => {
                let mut total = self.usage.lock().unwrap();
                match total.as_mut() {
                    Some(existing) => *existing += usage,
                    None => *total = Some(usage),
                }
            }
            Event::Delta { start, text } => {
                if self.status.is_some() {
                    self.stream.send_modify(|buffer| {
                        if start { buffer.clear(); }
                        buffer.push_str(&text);
                    });
                }
                if !start { return; }
                move_on();
                self.show(|status| status.set_task(&self.conversation, "Thinking"));
            }
            Event::Text(text) => {
                log::info!("STREAM text: {text:?}");
                move_on();
                self.show(|status| status.set_task(&self.conversation, "Thinking"));
            }
            Event::ToolUse(tool) => {
                log::info!("STREAM tool: {tool}");
                move_on();
                self.show(|status| status.set_task(&self.conversation, &format!("Running {tool}")));
                steps.push(Step { what: tool, done: false });
            }
        }
        self.show(|status| status.set_steps(&self.conversation, steps.clone()));
    }

    fn show(&self, what: impl FnOnce(&Status)) {
        if let Some(status) = &self.status {
            what(status);
        }
    }

    /// The steps taken, to keep with the reply, and what they used.
    pub(super) fn taken(self) -> (Vec<String>, Option<Usage>) {
        (self.steps.into_inner().unwrap().into_iter().map(|step| step.what).collect(), self.usage.into_inner().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (steps, usage) = tracker.taken();
        assert_eq!(steps, vec!["bash: cargo test"]);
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
