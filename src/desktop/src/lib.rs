//! Saambha, in one process: the agent that runs commands (agent), the local HTTPS API the
//! hotkey, CLI and agent use (server), speech in and out (voice_input, voice_output), and the dot and chat panel on the
//! desktop (ui, a feature that builds for servers leave out), which can show a server elsewhere instead (--connect, --ssh). What they share sits here: the settings, the services they all call, the command line's requests to the API (cli), what Saambha is
//! doing (status), the open conversation, the database with the chat history and the artifacts, the logs, and compose, which wires them up.
//! Everything but the UI runs on a tokio runtime beside it.

pub mod agent;
pub mod agents;
pub mod artifact_chats;
pub mod artifacts;
pub mod cli;
pub mod compose;
pub mod database;
pub mod file_watch;
pub mod frontmatter;
pub mod history;
pub mod http;
pub mod kept_map;
pub mod listen;
pub mod listings;
pub mod logs;
pub mod open_conversation;
pub mod refs;
pub mod runs;
pub mod server;
pub mod services;
pub mod settings;
pub mod shortcut;
pub mod skill_scripts;
pub mod status;
pub mod subtasks;
pub mod tasks;
pub mod titles;
#[cfg(feature = "ui")]
pub mod ui;
pub mod voice_input;
pub mod voice_output;
pub mod watches;

use std::future::Future;
use std::pin::Pin;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
