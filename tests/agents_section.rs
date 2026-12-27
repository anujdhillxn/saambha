//! The Settings Harnesses and Agents pages (AGENT-4 to AGENT-7, opened from the rail, CHAT-10), from
//! the desktop: its Defaults for new conversations pickers, read and clicked through the accessibility
//! tree, checked against preferences.json, the chat's own pickers and a restart; and its agents, from
//! AGENT.md files written to fresh repos (SAAMBHA_AGENT_REPOS) with random names and settings.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use support::word;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use serde_json::Value;
use support::{App, desktop, eventually};

const PREFERENCES: &str = ".local/share/saambha/preferences.json";
const DEFAULTS: &str = "Defaults for new conversations";
/// The Harnesses page's title; its harness segments sit directly under it, unlabelled (CHAT-23).
const HARNESSES: &str = "Harnesses";
/// The Harnesses page's first field label (CHAT-23): the page is the defaults (CHAT-21).
const MODEL: &str = "Model";
const AGENTS: &str = "Agents";
/// Model ids the fake `agy models` lists, for an agent's AGENT.md to name.
const AGY_IDS: [&str; 3] = ["gemini-4-hydrogen-high", "gemini-4-hydrogen-low", "gemini-4-neon-medium"];

fn random(seed: u8) -> u64 {
    RandomState::new().hash_one(seed)
}

fn preferences(app: &App) -> Value {
    serde_json::from_str(&app.file(PREFERENCES)).unwrap_or(Value::Null)
}

/// What the section's defaults show: between the Harnesses title and the About heading.
async fn defaults(app: &App) -> String {
    let out = desktop(app.pid(), &["under", HARNESSES, "About"]).await;
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// What the section shows below its Agents heading.
async fn agents(app: &App) -> String {
    let out = desktop(app.pid(), &["under", AGENTS, "end of the section"]).await;
    String::from_utf8_lossy(&out.stdout).into_owned()
}

async fn open_agents(app: &App) {
    open_settings(app).await;
    app.pick(AGENTS).await;
    expect_agents_page(app).await;
}

/// CHAT-21, CHAT-23: the selected page takes the conversation's place.
async fn expect_agents_page(app: &App) {
    assert!(eventually(async || {
        let item = desktop(app.pid(), &["item", AGENTS]).await;
        let shown = app.on_screen().await;
        String::from_utf8_lossy(&item.stdout).lines().any(|l| l == "state: selected")
            && !shown.iter().any(|s| matches!(s.as_str(), "Send" | "Effort"))
    }).await, "CHAT-21: opened Settings on Agents; expected Agents selected instead of Harnesses and no chat composer; saw {:?}", app.on_screen().await);
    assert!(eventually(async || {
        let tree = support::nodes(app).await;
        let Some(edge) = tree.iter().filter(|n| n.name == HARNESSES).map(|n| n.right()).min() else { return false; };
        let labels: Vec<_> = tree.iter().filter(|n| n.role == "label" && n.shown() && n.at[0] > edge).collect();
        let Some(title) = labels.iter().find(|n| n.name == AGENTS) else { return false; };
        let Some(first) = labels.iter().filter(|n| n.at[1] >= title.bottom()).min_by_key(|n| n.at[1]) else { return false; };
        assert!(labels.iter().filter(|n| n.name == AGENTS).count() == 1,
            "CHAT-23: picked Agents; expected a single page title; saw {labels:?}");
        assert!((title.at[0] - first.at[0]).abs() <= 2 && title.at[3] > first.at[3],
            "CHAT-23: picked Agents; expected title larger than and left aligned with first label; saw {title:?}, {first:?}");
        true
    }).await, "CHAT-21, CHAT-23: picked Agents; expected title and first content label below it to the right of Settings list; saw {:?}", support::nodes(app).await);
}

async fn open_settings(app: &App) {
    app.click("Settings").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == MODEL)).await,
        "AGENT-4, CHAT-21: clicked the rail's Settings; expected {DEFAULTS:?} on Harnesses, with its {MODEL:?} field; on screen: {:?}", app.on_screen().await);
}

async fn selected(app: &App, name: &str) -> bool {
    let out = desktop(app.pid(), &["states", name]).await;
    String::from_utf8_lossy(&out.stdout).lines().any(|s| matches!(s, "pressed" | "checked" | "selected"))
}

/// The models the chat's own picker (CHAT-11) offers for [harness], read from its popover; [shown] is
/// its pick ("<harness> · <model>"). It leaves the popover open (clicking its button doesn't close it
/// from the accessibility tree), so it's done on an app of its own.
async fn chat_models(app: &App, shown: &str, harness: &str) -> Vec<String> {
    let label = format!("{shown} ▾");
    let press = async |name: &str| assert!(eventually(async || desktop(app.pid(), &["click-prefix", name]).await.status.success()).await,
        "CHAT-11: expected the chat's picker button {name:?}; on screen: {:?}", app.on_screen().await);
    press(&label).await;
    app.click(harness).await;
    let now = format!("{harness} · ");
    let found = std::cell::RefCell::new(None);
    let read = eventually(async || {
        let nodes = support::nodes(app).await;
        if !nodes.iter().any(|n| n.name.starts_with(&now)) { return false; }
        // The picker's combined accessible name can include slider values. Read the
        // individual choices between the two field labels, preserving whole names.
        let Some(start) = nodes.iter().position(|n| n.name == MODEL) else { return false };
        let fields = &nodes[start + 1..];
        let Some(end) = fields.iter().position(|n| n.name == "Effort") else { return false };
        let models: Vec<_> = fields[..end].iter()
            .filter(|n| matches!(n.role.as_str(), "button" | "push button" | "toggle button" | "radio button"))
            .map(|n| n.name.clone()).collect();
        if models.is_empty() { return false; }
        *found.borrow_mut() = Some(models);
        true
    }).await;
    assert!(read, "CHAT-11: opened the chat's picker ({label:?}) and picked harness {harness}; expected it to offer {harness}'s models; on screen: {:?}", app.on_screen().await);
    assert!(selected(app, harness).await, "CHAT-11: expected {harness} active in the chat segments");
    found.into_inner().unwrap()
}

/// The chat's own pick label for the shown conversation, "<harness> · <model>" (CHAT-11).
async fn chat_pick(app: &App) -> Option<String> {
    app.on_screen().await.into_iter().find(|s| s.contains(" · ") && !s.contains('▾') && ["claude", "agy", "builtin"].iter().any(|h| s.starts_with(h)))
}

/// CHAT-21, CHAT-22, CHAT-26: Settings keeps the last page, valid edits and chat draft across switches.
#[tokio::test]
async fn settings_keep_the_selected_page_and_the_chat_draft() {
    let app = App::start("claude", &[], &[]).await;
    app.click_dot().await;
    let draft = word();
    assert!(eventually(async || desktop(app.pid(), &["type", &draft]).await.status.success()).await,
        "CHAT-21: expected to enter draft {draft:?} before opening Settings; saw {:?}", app.on_screen().await);
    open_settings(&app).await;
    for (page, field) in [("Harnesses", "Effort"), ("Voice", "Microphone"), ("Desktop", "Voice shortcut"), ("Advanced", "Skills directory"), ("About", "Copy version")] {
        app.pick(page).await;
        assert!(eventually(async || app.on_screen().await.iter().any(|s| s == field)).await,
            "CHAT-21: expected {field} on {page}, saw {:?}", app.on_screen().await);
        let shown = app.on_screen().await;
        assert!(!shown.iter().any(|s| matches!(s.as_str(), "Save" | "Continue" | "Test connection" | "Test speaker" | "Skip voice")),
            "CHAT-22: expected no save, setup or test controls on {page}; saw {shown:?}");
    }
    app.click("Conversations").await;
    assert!(eventually(async || {
        let field = desktop(app.pid(), &["field"]).await;
        field.status.success() && String::from_utf8_lossy(&field.stdout).trim() == draft
    }).await, "CHAT-21: the conversation lost its draft");
    app.click("Settings").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Copy version")).await,
        "CHAT-21: Settings did not return to About; saw {:?}", app.on_screen().await);

    rapid_settings_switching_shows_only_last_page_once(&app).await;
    leaving_settings_saves_advanced_field(&app).await;
}

/// AGENT-4, AGENT-5, CHAT-10
#[tokio::test]
async fn the_defaults_pickers_save_the_defaults_for_new_conversations_only() {
    let app = App::start("claude", &[], &[]).await;
    app.click_dot().await;
    assert!(eventually(async || chat_pick(&app).await.is_some()).await,
        "CHAT-11: opened the chat; expected its harness and model pick (\"claude · <model>\"); on screen: {:?}", app.on_screen().await);
    let shown_before = chat_pick(&app).await.unwrap();
    let claude_model = shown_before.split(" · ").nth(1).unwrap().to_string();
    let (agy_models, claude_models) = {
        let mut read = Vec::new();
        for harness in ["agy", "claude"] {
            let other = App::start("claude", &[], &[]).await;
            other.click_dot().await;
            assert!(eventually(async || chat_pick(&other).await.is_some()).await,
                "CHAT-11: opened the chat; expected its harness and model pick; on screen: {:?}", other.on_screen().await);
            read.push(chat_models(&other, &chat_pick(&other).await.unwrap(), harness).await);
        }
        (read.remove(0), read.remove(0))
    };

    open_settings(&app).await;
    assert!(eventually(async || selected(&app, "claude").await && selected(&app, &claude_model).await).await,
        "AGENT-4: expected the Claude segment selected and {claude_model} selected in the list");
    app.click("agy").await;
    assert!(eventually(async || selected(&app, "agy").await && !selected(&app, "claude").await).await,
        "AGENT-4: only the agy segment should be selected");
    let saved = async || preferences(&app)["harness"] == "agy";
    assert!(eventually(saved).await,
        "AGENT-5: picked harness agy under {DEFAULTS:?}; expected preferences.json's default harness agy at once; it's {}", preferences(&app));
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        agy_models.iter().all(|m| shown.contains(m))
            && !claude_models.iter().any(|m| !agy_models.contains(m) && shown.contains(m))
    }).await, "AGENT-4: expected agy models {agy_models:?} directly in Defaults, without Claude models {claude_models:?}; saw {}", defaults(&app).await);

    let mut others = Vec::new();
    for model in &agy_models {
        if !selected(&app, model).await { others.push(model); }
    }
    assert_eq!(others.len() + 1, agy_models.len(), "AGENT-4: expected one active model in {agy_models:?}");
    assert!(!others.is_empty(), "test setup: expected at least two agy models");
    let model = others[random(1) as usize % others.len()].as_str();
    app.click(model).await;
    assert!(eventually(async || selected(&app, model).await && preferences(&app)["models"]["agy"] == model).await,
        "AGENT-5: picked model {model} for harness agy under {DEFAULTS:?}; expected preferences.json to keep it as agy's model at once; it's {}", preferences(&app));

    let step = 1 + random(2) as usize % 2;
    let effort = ["low", "medium", "high"][step];
    let slider = desktop(app.pid(), &["slider", &step.to_string()]).await;
    assert_eq!(String::from_utf8_lossy(&slider.stdout).trim(), format!("0 2 {step}"), "AGENT-4: agy effort slider");
    assert!(eventually(async || preferences(&app)["effort"] == effort).await,
        "AGENT-5: picked effort {effort} under {DEFAULTS:?}; expected preferences.json's default effort {effort} at once; it's {}", preferences(&app));

    // Back to claude shows claude's kept model, and agy again shows the one picked for it.
    app.click("claude").await;
    assert!(eventually(async || selected(&app, &claude_model).await).await,
        "AGENT-5: picked agy with model {model}, then claude again under {DEFAULTS:?}; expected claude's kept model {claude_model:?} shown; it shows:\n{}", defaults(&app).await);
    app.click("agy").await;
    assert!(eventually(async || selected(&app, model).await).await,
        "AGENT-5: picked model {model} for agy, switched to claude and back to agy under {DEFAULTS:?}; expected agy's kept model {model:?} shown; it shows:\n{}", defaults(&app).await);

    // The conversation the chat shows keeps what it runs with; the next New conversation starts from the defaults.
    app.click("Conversations").await;
    assert!(eventually(async || chat_pick(&app).await.as_deref() == Some(shown_before.as_str())).await,
        "AGENT-5: the chat showed New conversation as {shown_before:?}, then agy · {model} was picked under {DEFAULTS:?}; expected the conversation shown to keep {shown_before:?}");
    app.click("New conversation").await;
    let wanted = format!("agy · {model}");
    assert!(eventually(async || chat_pick(&app).await.as_deref() == Some(wanted.as_str())).await,
        "AGENT-5: picked agy · {model} ({effort} effort) under {DEFAULTS:?}, then clicked New conversation; expected it to start from {wanted:?}; it shows {:?}", chat_pick(&app).await);

    // A pick in the chat leaves the defaults as they are (CHAT-11).
    let before = preferences(&app);
    app.click(&format!("{wanted} ▾")).await;
    app.click("claude").await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let after = preferences(&app);
    assert!(after["harness"] == "agy" && after["models"]["agy"] == model && after["effort"] == effort,
        "AGENT-5, CHAT-11: with defaults agy · {model} ({effort}), picked claude in the chat's own picker; expected the defaults left as they were ({before}); preferences.json is {after}");

    // They hold across restarts.
    let app = app.restart(&[]).await;
    app.click_dot().await;
    open_settings(&app).await;
    assert!(eventually(async || {
        let slider = desktop(app.pid(), &["slider"]).await;
        selected(&app, "agy").await && selected(&app, model).await
            && String::from_utf8_lossy(&slider.stdout).trim() == format!("0 2 {step}")
    }).await,
        "AGENT-5: picked agy · {model}, {effort} effort under {DEFAULTS:?}, then restarted; expected them still shown there; it shows:\n{}", defaults(&app).await);
}

/// An agent's settings, as its AGENT.md gives them.
struct Agent {
    name: String,
    description: String,
    harness: &'static str,
    model: Option<&'static str>,
    network: bool,
    cpus: u64,
    memory: String,
    time: String,
    tools: String,
    credentials: String,
    writes: String,
    reads: String,
}

impl Agent {
    /// An agent known only by [name], to find its entry.
    fn named(name: &str) -> Agent {
        Agent { name: name.into(), ..Agent::random("claude", None, false) }
    }

    fn random(harness: &'static str, model: Option<&'static str>, network: bool) -> Agent {
        Agent {
            name: word(),
            description: format!("{} {} {}", word(), word(), word()),
            harness,
            model,
            network,
            cpus: 2 + random(3) % 7,
            memory: format!("{}G", 11 + random(4) % 80),
            time: format!("{}m", 101 + random(5) % 800),
            tools: ["Bash, Read", "Read, Grep", "Edit, Write"][random(6) as usize % 3].into(),
            credentials: format!("TOKEN_{}", word().to_uppercase()),
            writes: format!("w{}", word()),
            reads: format!("r{}", word()),
        }
    }

    fn agent_md(&self) -> String {
        let model = self.model.map(|m| format!("model: {m}\n")).unwrap_or_default();
        format!("---\nname: {}\ndescription: {}\nharness: {}\n{model}network: {}\ncpus: {}\nmemory: {}\ntime: {}\ntools: {}\ncredentials: {}\nwrites: {}\nreads: {}\n---\nWork on the task.\n",
            self.name, self.description, self.harness, if self.network { "on" } else { "off" }, self.cpus, self.memory, self.time, self.tools, self.credentials, self.writes, self.reads)
    }

    fn write(&self, repo: &Path) {
        let dir = repo.join(".saambha/agents").join(&self.name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("AGENT.md"), self.agent_md()).unwrap();
    }
}

/// A fresh git repo holding [agents].
fn repo(agents: &[&Agent]) -> tempfile::TempDir {
    let repo = support::git::temp_repo();
    for agent in agents { agent.write(repo.path()); }
    support::git::git_ok(repo.path(), &["init", "-q"]);
    repo
}

/// The lines of what the section shows about [agent]: from the line naming it to the next agent's.
fn entry<'a>(shown: &'a str, agent: &Agent, others: &[&Agent]) -> Option<Vec<&'a str>> {
    let lines: Vec<&str> = shown.lines().collect();
    let start = lines.iter().position(|l| l.split('\t').nth(1) == Some(agent.name.as_str()) || l.split('\t').any(|c| c == agent.name))?;
    let end = lines[start + 1..].iter().position(|l| others.iter().any(|o| l.split('\t').any(|c| c == o.name)))
        .map_or(lines.len(), |at| start + 1 + at);
    Some(lines[start..end].to_vec())
}

/// Checks [agent]'s entry shows its name, description, repo and settings; [model] what it should show as its model.
fn check_entry(shown: &str, agent: &Agent, others: &[&Agent], repo: &Path, model: &str, when: &str) {
    let lines = entry(shown, agent, others).unwrap_or_else(|| panic!(
        "AGENT-6: {when}; expected agent {:?} (from {}/.saambha/agents/{}/AGENT.md) listed under {AGENTS:?}; the section shows:\n{shown}",
        agent.name, repo.display(), agent.name));
    let text = lines.join("\n");
    let lower = text.to_lowercase();
    let repo_name = repo.file_name().unwrap().to_string_lossy();
    let has = |id: &str, what: &str, value: &str| assert!(text.contains(value),
        "{id}: {when}; agent {:?}'s AGENT.md gives {what} {value:?}; expected its entry to show it; its entry shows:\n{text}", agent.name);
    has("AGENT-6", "the description", &agent.description);
    has("AGENT-6", "the repo (its folder's name)", &repo_name);
    has("AGENT-7", "the harness", agent.harness);
    has("AGENT-7", if agent.model.is_some() { "the model" } else { "no model, so the harness's default" }, model);
    has("AGENT-7", "a CPU limit of", &agent.cpus.to_string());
    has("AGENT-7", "a memory limit of", agent.memory.trim_end_matches('G'));
    let minutes: u64 = agent.time.trim_end_matches('m').parse().unwrap();
    let times: Vec<&str> = lines.iter().copied().filter(|l| l.to_lowercase().contains("time")).collect();
    assert!(times.iter().any(|l| shows_minutes(l, minutes)),
        "AGENT-7: {when}; agent {:?}'s AGENT.md gives a time limit of {} ({minutes} minutes); expected its entry to show that duration (as minutes, hours, or hours and minutes); its lines about time: {times:?}; its entry shows:\n{text}",
        agent.name, agent.time);
    for tool in agent.tools.split(", ") { has("AGENT-7", "the tool", tool); }
    has("AGENT-7", "the credential", &agent.credentials);
    has("AGENT-7", "a path it writes", &agent.writes);
    has("AGENT-7", "a path it reads", &agent.reads);
    assert!(lower.contains("network"),
        "AGENT-7: {when}; agent {:?}'s AGENT.md gives network {}; expected its entry to say whether it has the network; its entry shows:\n{text}",
        agent.name, if agent.network { "on" } else { "off" });
    // The last agent's lines run on past its entry (into the chat beside the sidebar): its entry ends
    // at the last line showing one of its settings.
    let values = [agent.description.as_str(), &agent.credentials, &agent.writes, &agent.reads, &agent.memory, &agent.time, &agent.tools];
    let last = lines.iter().rposition(|l| values.iter().any(|v| l.contains(v))).unwrap_or(0);
    let lines = &lines[..=last];
    let text = lines.join("\n");
    assert!(!lines.iter().any(|l| ["text", "entry", "combo box", "spin button", "check box", "toggle button"].contains(&l.split('\t').next().unwrap_or(""))),
        "AGENT-7: {when}; expected agent {:?}'s settings shown, not changeable; its entry has controls:\n{text}", agent.name);
}

/// Whether [line] shows a duration of [minutes]: as minutes ("420m"), hours ("7h"), or both ("1h 41m").
fn shows_minutes(line: &str, minutes: u64) -> bool {
    let line = line.to_lowercase().replace(' ', "");
    let (h, m) = (minutes / 60, minutes % 60);
    line.contains(&format!("{minutes}m")) || (m == 0 && line.contains(&format!("{h}h"))) || line.contains(&format!("{h}h{m}m"))
}

/// The network part of [agent]'s entry: its lines mentioning the network.
fn network_shown(shown: &str, agent: &Agent, others: &[&Agent]) -> Vec<String> {
    entry(shown, agent, others).unwrap_or_default().into_iter().filter(|l| l.to_lowercase().contains("network")).map(String::from).collect()
}

/// AGENT-6, AGENT-7, CHAT-10
#[tokio::test]
async fn the_section_lists_every_agent_with_its_settings_as_they_are() {
    let (a, b) = (Agent::random("claude", None, random(7).is_multiple_of(2)), Agent::random("agy", Some(AGY_IDS[random(8) as usize % 3]), random(9).is_multiple_of(2)));
    let c = Agent::random("claude", Some("claude-opus-5-5"), false);
    let (one, two) = (repo(&[&a, &b]), repo(&[&c]));
    let repos = format!("{},{}", one.path().display(), two.path().display());
    let app = App::start("claude", &[("AGENT_REPOS", &repos)], &[]).await;
    app.click_dot().await;
    assert!(eventually(async || chat_pick(&app).await.is_some()).await,
        "CHAT-11: opened the chat; expected its harness and model pick; on screen: {:?}", app.on_screen().await);
    let claude_default = chat_pick(&app).await.unwrap().split(" · ").nth(1).unwrap().to_string();
    let listed = app.cli(&["agents"], &[], None);
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();

    open_agents(&app).await;
    let all = [&a, &b, &c];
    let when = format!("SAAMBHA_AGENT_REPOS={repos} (`saambha agents` lists: {listed:?}); opened the Agents page");
    assert!(eventually(async || { let s = agents(&app).await; all.iter().all(|x| entry(&s, x, &[]).is_some()) }).await,
        "AGENT-6: {when}; expected agents {:?}, {:?} and {:?} listed under {AGENTS:?}; it shows:\n{}", a.name, b.name, c.name, agents(&app).await);
    let shown = agents(&app).await;
    for (agent, repo, model) in [(&a, one.path(), claude_default.as_str()), (&b, one.path(), b.model.unwrap()), (&c, two.path(), "claude-opus-5-5")] {
        let others: Vec<&Agent> = all.iter().copied().filter(|x| x.name != agent.name).collect();
        check_entry(&shown, agent, &others, repo, model, &when);
    }
    assert!(!shown.contains("No agents"), "AGENT-6: {when}; expected the agents listed, not \"No agents\"; it shows:\n{shown}");

    // Edited while the app runs: the section shows the AGENT.md as it is each time it opens.
    let before = network_shown(&shown, &a, &[&b, &c]);
    let mut edited = Agent::random("claude", Some("claude-opus-5-5"), !a.network);
    edited.name = a.name.clone();
    edited.write(one.path());
    app.click("Conversations").await;
    app.click("Settings").await;
    expect_agents_page(&app).await;
    let when = format!("rewrote agent {:?}'s AGENT.md (network {}, {} CPUs, {} memory, {} time, credential {}) while the section was closed, then opened it again",
        a.name, if edited.network { "on" } else { "off" }, edited.cpus, edited.memory, edited.time, edited.credentials);
    assert!(eventually(async || agents(&app).await.contains(&edited.credentials)).await,
        "AGENT-7: {when}; expected the new settings shown; the section shows:\n{}", agents(&app).await);
    let shown = agents(&app).await;
    check_entry(&shown, &edited, &[&b, &c], one.path(), "claude-opus-5-5", &when);
    let after = network_shown(&shown, &edited, &[&b, &c]);
    assert_ne!(before, after,
        "AGENT-7: {when}; network went from {} to {}; expected the entry's network to change; it showed {before:?} and now {after:?}",
        if a.network { "on" } else { "off" }, if edited.network { "on" } else { "off" });
}

/// AGENT-6. Saambha's own repo may hold agents (it does where Saambha's repo is there, as in CI): the
/// section lists whatever `saambha agents` lists, an agent_repos repo with no agents adds none, and it
/// reads "No agents" just when there are none.
#[tokio::test]
async fn an_agent_repo_with_none_adds_none_and_no_agents_shows_only_when_none_are_listed() {
    let empty = repo(&[]);
    let app = App::start("claude", &[("AGENT_REPOS", &empty.path().to_string_lossy())], &[]).await;
    let out = app.cli(&["agents"], &[], None);
    assert!(out.status.success(), "AGENT-6: ran `saambha agents` with SAAMBHA_AGENT_REPOS={}; it failed: {out:?}", empty.path().display());
    let listed = String::from_utf8_lossy(&out.stdout).into_owned();
    let names: Vec<&str> = listed.lines().filter_map(|l| l.split_once(':').map(|(n, _)| n.trim())).filter(|n| !n.is_empty()).collect();
    let when = format!("SAAMBHA_AGENT_REPOS={} holds no agents (`saambha agents` lists {listed:?}); opened the Agents page", empty.path().display());
    app.click_dot().await;
    open_agents(&app).await;

    let shows = async || {
        let shown = agents(&app).await;
        let none = shown.lines().any(|l| l.split('\t').nth(1).is_some_and(|n| n.trim_matches(['\'', '"']) == "No agents"));
        let all = names.iter().all(|n| entry(&shown, &Agent::named(n), &[]).is_some());
        if names.is_empty() { none } else { all && !none }
    };
    let wanted = if names.is_empty() { "it to read \"No agents\"".to_string() } else { format!("Saambha's own agents {names:?} listed, and not \"No agents\"") };
    assert!(eventually(shows).await, "AGENT-6: {when}; expected {wanted}; it shows:\n{}", agents(&app).await);
    let shown = agents(&app).await;
    assert!(!shown.contains(&*empty.path().to_string_lossy()),
        "AGENT-6: {when}; expected no agent listed from {} (it holds none); it shows:\n{shown}", empty.path().display());
}

/// CHAT-6: the sidebar toggle is the leftmost header button above the rail.
async fn exits(app: &App) -> [String; 3] {
    let tree = support::nodes(app).await;
    let rail = tree.iter().find(|n| n.name == "Conversations");
    let toggle = tree.iter().filter(|n| n.role.ends_with("button") && n.shown()
        && rail.is_some_and(|r| n.bottom() <= r.at[1])).min_by_key(|n| n.at[0])
        .unwrap_or_else(|| panic!("CHAT-6: expected sidebar toggle above rail; saw {tree:?}")).name.clone();
    ["Conversations".into(), toggle, "Close".into()]
}

/// Leave without waiting for a save or pressing Enter, then return via the rail.
async fn leave_and_return(app: &App, exit: &str, edit: &str) {
    app.click(exit).await;
    assert!(eventually(async || {
        if exit == "Close" {
            !app.on_screen().await.iter().any(|s| s == "Close")
        } else {
            chat_pick(app).await.is_some()
        }
    }).await, "CHAT-21, CHAT-22: {edit}, clicked {exit}; expected Settings gone and {}; saw {:?}",
        if exit == "Close" { "chat hidden" } else { "conversation visible" }, app.on_screen().await);
    if exit == "Close" { app.click_dot().await; }
    app.click("Settings").await;
}

/// CHAT-21, CHAT-22, AGENT-5: leave directly from a new default model.
#[tokio::test]
async fn leaving_settings_saves_model() {
    let app = App::start("agy", &[], &[]).await;
    app.click_dot().await;
    open_settings(&app).await;
    let models = ["gemini-4-hydrogen", "gemini-4-neon"];
    for exit in &exits(&app).await {
        assert!(eventually(async || selected(&app, models[0]).await || selected(&app, models[1]).await).await,
            "AGENT-4: expected agy model selected from {models:?}; saw {:?}", app.on_screen().await);
        let model = models[usize::from(selected(&app, models[0]).await)];
        app.click(model).await;
        leave_and_return(&app, exit, model).await;
        assert!(eventually(async || selected(&app, model).await && preferences(&app)["models"]["agy"] == model).await,
            "CHAT-21, CHAT-22, AGENT-5: picked agy model {model}, immediately clicked {exit}, returned to Settings; expected it selected and saved; preferences {}, saw {:?}", preferences(&app), app.on_screen().await);
    }
}

/// CHAT-21, CHAT-22, CHAT-26: leaving a focused field commits a valid edit.
async fn leaving_settings_saves_advanced_field(app: &App) {
    app.pick("Advanced").await;
    for exit in &exits(app).await {
        let path = format!("/tmp/{}", word());
        assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Skills directory")
            && desktop(app.pid(), &["focus-field"]).await.status.success()).await
            && desktop(app.pid(), &["type", &path]).await.status.success(),
            "CHAT-26: expected to edit Skills directory to {path}; saw {:?}", app.on_screen().await);
        leave_and_return(app, exit, &path).await;
        let field = async || String::from_utf8_lossy(&desktop(app.pid(), &["field"]).await.stdout).trim().to_owned();
        assert!(eventually(async || {
            let prefs = preferences(app);
            let saved = &prefs["advanced"]["skills_dir"];
            (saved == &path || saved == &serde_json::json!([path])) && field().await == path
        }).await, "CHAT-21, CHAT-22, CHAT-26: edited Skills directory to {path}, immediately clicked {exit}, returned to Settings; expected saved path in Advanced; preferences {}, field {:?}, saw {:?}", preferences(app), field().await, app.on_screen().await);
    }
}

/// CHAT-21: no waits for intermediate pages to load.
async fn rapid_settings_switching_shows_only_last_page_once(app: &App) {
    let pages = ["Agents", "Voice", "Desktop", "Advanced", "About", "Harnesses"];
    let mut picks = vec!["pick-many"];
    picks.extend(pages.repeat(3));
    picks.push("Desktop");
    assert!(desktop(app.pid(), &picks).await.status.success(),
        "CHAT-21: expected to click {picks:?} in succession; saw {:?}", app.on_screen().await);
    assert!(eventually(async || {
        let item = desktop(app.pid(), &["item", "Desktop"]).await;
        let shown = app.on_screen().await;
        String::from_utf8_lossy(&item.stdout).lines().any(|l| l == "state: selected")
            && shown.iter().filter(|s| *s == "Voice shortcut").count() == 1
            && !shown.iter().any(|s| matches!(s.as_str(), "Microphone" | "Skills directory" | "Copy version" | "Effort"))
    }).await, "CHAT-21: picked {pages:?} three times then Desktop; expected Desktop highlighted, Voice shortcut once and no other page contents; saw {:?}", app.on_screen().await);
}
