use std::sync::{Arc, Mutex};

use crate::agent::{Event, Usage};
use crate::status::{Status, Step};

/// The steps an agent takes in a conversation as it works, shown as it takes them and kept with its reply.
pub(super) struct StepTracker {
    status: Arc<Status>,
    conversation: String,
    steps: Mutex<Vec<Step>>,
    usage: Mutex<Option<Usage>>,
}

impl StepTracker {
    pub(super) fn new(status: Arc<Status>, conversation: &str) -> Self {
        StepTracker { status, conversation: conversation.into(), steps: Mutex::default(), usage: Mutex::default() }
    }

    pub(super) fn on_event(&self, event: Event) {
        let mut steps = self.steps.lock().unwrap();
        // A step is done once the agent moves on: to its next step, or to saying something.
        let mut move_on = || if let Some(last) = steps.last_mut() { last.done = true };
        match event {
            Event::Usage(usage) => *self.usage.lock().unwrap() = Some(usage),
            Event::Text(text) => {
                log::info!("STREAM text: {text:?}");
                move_on();
                self.status.set_task(&self.conversation, "Thinking");
            }
            Event::ToolUse(tool) => {
                log::info!("STREAM tool: {tool}");
                move_on();
                self.status.set_task(&self.conversation, &format!("Running {tool}"));
                steps.push(Step { what: tool, done: false });
            }
        }
        self.status.set_steps(&self.conversation, steps.clone());
    }

    /// The steps taken, to keep with the reply, and what they used.
    pub(super) fn taken(self) -> (Vec<String>, Option<Usage>) {
        (self.steps.into_inner().unwrap().into_iter().map(|step| step.what).collect(), self.usage.into_inner().unwrap())
    }
}
