//! The sidebar's Agents section (specs/agents.md AGENT-4 to AGENT-7, opened from the rail, CHAT-10), from
//! the desktop: its Defaults for new conversations pickers, read and clicked through the accessibility
//! tree, checked against preferences.json, the chat's own pickers and a restart; and its agents, from
//! AGENT.md files written to fresh repos (SAAMBHA_AGENT_REPOS) with random names and settings.
//! The spec doesn't name the pickers: each is found under the Defaults heading by the pick it shows.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use support::{App, desktop, eventually};

const PREFERENCES: &str = ".local/share/saambha/preferences.json";
const DEFAULTS: &str = "Defaults for new conversations";
/// The heading of the section's agents (AGENT-6), below the defaults.
const AGENTS: &str = "Agents";
/// Model ids the fake `agy models` lists, for an agent's AGENT.md to name.
const AGY_IDS: [&str; 3] = ["gemini-4-hydrogen-high", "gemini-4-hydrogen-low", "gemini-4-neon-medium"];

/// Held for the whole of each test, so one's clicks can't land on another's app.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn random(seed: u8) -> u64 {
    RandomState::new().hash_one(seed)
}

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = random(0);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

fn preferences(app: &App) -> Value {
    serde_json::from_str(&app.file(PREFERENCES)).unwrap_or(Value::Null)
}

/// What the section's defaults show: everything between its Defaults heading and its Agents heading.
async fn defaults(app: &App) -> String {
    let out = desktop(app.pid(), &["under", DEFAULTS, AGENTS]).await;
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// What the section shows below its Agents heading.
async fn agents(app: &App) -> String {
    let out = desktop(app.pid(), &["under", AGENTS, "end of the section"]).await;
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Opens the sidebar's Agents section from the rail, once its Defaults heading shows.
async fn open_agents(app: &App) {
    app.click("Agents").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == DEFAULTS)).await,
        "AGENT-4, CHAT-10: clicked the rail's Agents; expected the section to start with {DEFAULTS:?}; on screen: {:?}", app.on_screen().await);
}

/// Under the defaults, opens the picker showing [current] and picks [choice] from what it offers.
async fn pick_default(app: &App, what: &str, current: &str, choice: &str) -> Vec<String> {
    // An effort picker's pick ("low") is also in agy's model names: skip those when looking for it.
    let skip = if what == "effort" { "gemini" } else { "\u{2400}" };
    let opened = eventually(async || desktop(app.pid(), &["press-under", DEFAULTS, AGENTS, current, skip]).await.status.success()).await;
    assert!(opened, "AGENT-4: expected a {what} picker showing {current:?} under {DEFAULTS:?}; it shows:\n{}", defaults(app).await);
    // Its choices show a moment after it opens.
    eventually(async || app.on_screen().await.iter().any(|s| s == choice)).await;
    let offered = app.on_screen().await;
    let picked = eventually(async || desktop(app.pid(), &["pick", choice]).await.status.success()).await;
    assert!(picked, "AGENT-4: opened the {what} picker under {DEFAULTS:?} (showing {current:?}); expected {choice:?} offered; on screen: {offered:?}");
    offered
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
        *found.borrow_mut() = app.on_screen().await.into_iter().find(|s| s.starts_with(&now) && s.contains(" Model ") && s.contains(" Effort"));
        found.borrow().is_some()
    }).await;
    assert!(read, "CHAT-11: opened the chat's picker ({label:?}) and picked harness {harness}; expected it to offer {harness}'s models; on screen: {:?}", app.on_screen().await);
    let text = found.into_inner().unwrap();
    text.split(" Model ").nth(1).unwrap().split(" Effort").next().unwrap().split(' ').map(String::from).collect()
}

/// The chat's own pick label for the shown conversation, "<harness> · <model>" (CHAT-11).
async fn chat_pick(app: &App) -> Option<String> {
    app.on_screen().await.into_iter().find(|s| s.contains(" · ") && !s.contains('▾') && ["claude", "agy", "builtin"].iter().any(|h| s.starts_with(h)))
}

/// AGENT-4, AGENT-5, CHAT-10
#[tokio::test]
async fn the_defaults_pickers_save_the_defaults_for_new_conversations_only() {
    let _turn = ONE_AT_A_TIME.lock().await;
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

    open_agents(&app).await;
    let shown = defaults(&app).await;
    for (what, value) in [("harness", "claude"), ("model", claude_model.as_str())] {
        assert!(shown.contains(value),
            "AGENT-4: with no defaults picked, New conversation starts from claude · {claude_model}; expected the {what} picker under {DEFAULTS:?} to show {value:?}; it shows:\n{shown}");
    }

    // The harness picker offers agy; picking it saves it at once and shows agy's model.
    pick_default(&app, "harness", "claude", "agy").await;
    let saved = async || preferences(&app)["harness"] == "agy";
    assert!(eventually(saved).await,
        "AGENT-5: picked harness agy under {DEFAULTS:?}; expected preferences.json's default harness agy at once; it's {}", preferences(&app));
    assert!(eventually(async || { let s = defaults(&app).await; agy_models.iter().any(|m| s.contains(m.as_str())) && !s.contains(&claude_model) }).await,
        "AGENT-4, AGENT-5: picked harness agy under {DEFAULTS:?}; expected its model picker to show one of agy's models as the chat's picker offers them {agy_models:?}, not claude's {claude_model:?}; it shows:\n{}", defaults(&app).await);
    let agy_shown = { let s = defaults(&app).await; agy_models.iter().find(|m| s.contains(m.as_str())).unwrap().clone() };

    // The model picker offers agy's models, as the chat's does, and none of claude's; pick another one.
    let others: Vec<&String> = agy_models.iter().filter(|m| **m != agy_shown).collect();
    assert!(!others.is_empty(), "test setup: the chat's picker offers agy only {agy_models:?}; this test needs two");
    let model = others[random(1) as usize % others.len()].as_str();
    let offered = pick_default(&app, "model", &agy_shown, model).await;
    let missing: Vec<&String> = agy_models.iter().filter(|m| !offered.contains(m)).collect();
    let foreign: Vec<&String> = claude_models.iter().filter(|m| !agy_models.contains(m) && offered.contains(m)).collect();
    assert!(missing.is_empty() && foreign.is_empty(),
        "AGENT-4: opened the model picker under {DEFAULTS:?} with harness agy; expected agy's models as the chat's picker offers them {agy_models:?}, and none of claude's {claude_models:?}; missing {missing:?}, claude's offered {foreign:?}; on screen: {offered:?}");
    assert!(eventually(async || preferences(&app)["models"]["agy"] == model).await,
        "AGENT-5: picked model {model} for harness agy under {DEFAULTS:?}; expected preferences.json to keep it as agy's model at once; it's {}", preferences(&app));

    // Effort: a different one from the default.
    let effort = ["medium", "high"][random(2) as usize % 2];
    let shown = defaults(&app).await;
    let current_effort = ["low", "medium", "high"].into_iter()
        .find(|e| shown.lines().any(|l| !l.contains("gemini") && l.contains(e))).unwrap_or("low");
    pick_default(&app, "effort", current_effort, effort).await;
    assert!(eventually(async || preferences(&app)["effort"] == effort).await,
        "AGENT-5: picked effort {effort} under {DEFAULTS:?}; expected preferences.json's default effort {effort} at once; it's {}", preferences(&app));

    // Back to claude shows claude's kept model, and agy again shows the one picked for it.
    pick_default(&app, "harness", "agy", "claude").await;
    assert!(eventually(async || defaults(&app).await.contains(&claude_model)).await,
        "AGENT-5: picked agy with model {model}, then claude again under {DEFAULTS:?}; expected claude's kept model {claude_model:?} shown; it shows:\n{}", defaults(&app).await);
    pick_default(&app, "harness", "claude", "agy").await;
    assert!(eventually(async || defaults(&app).await.contains(model)).await,
        "AGENT-5: picked model {model} for agy, switched to claude and back to agy under {DEFAULTS:?}; expected agy's kept model {model:?} shown; it shows:\n{}", defaults(&app).await);

    // The conversation the chat shows keeps what it runs with; the next New conversation starts from the defaults.
    app.click("Conversations").await;
    assert_eq!(chat_pick(&app).await.as_deref(), Some(shown_before.as_str()),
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
    open_agents(&app).await;
    assert!(eventually(async || { let s = defaults(&app).await; s.contains("agy") && s.contains(model) && s.contains(effort) }).await,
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
    let repo = tempfile::Builder::new().prefix(&format!("repo-{}-", word())).tempdir().unwrap();
    for agent in agents { agent.write(repo.path()); }
    let out = Command::new("git").current_dir(repo.path()).args(["init", "-q"]).output().unwrap();
    assert!(out.status.success(), "test setup: git init failed: {out:?}");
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
    assert!(times.iter().any(|l| seconds_in(l) == Some(minutes * 60)),
        "AGENT-7: {when}; agent {:?}'s AGENT.md gives a time limit of {} ({minutes} minutes); expected its entry to show that duration (in any units: days, hours, minutes, seconds); its lines about time: {times:?}; its entry shows:\n{text}",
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

/// The duration [line] reads, in seconds: the sum of its number-and-unit pairs ("7h", "1h 30m",
/// "420 min", "2 hours", "25200s"), or None when it has none.
fn seconds_in(line: &str) -> Option<u64> {
    let chars: Vec<char> = line.chars().collect();
    let (mut at, mut total, mut found) = (0, 0f64, false);
    while at < chars.len() {
        if !chars[at].is_ascii_digit() || (at > 0 && chars[at - 1].is_alphanumeric()) { at += 1; continue; }
        let start = at;
        while at < chars.len() && (chars[at].is_ascii_digit() || chars[at] == '.') { at += 1; }
        let number: f64 = chars[start..at].iter().collect::<String>().parse().ok()?;
        while at < chars.len() && chars[at] == ' ' { at += 1; }
        let unit_start = at;
        while at < chars.len() && chars[at].is_ascii_alphabetic() { at += 1; }
        let unit: String = chars[unit_start..at].iter().collect::<String>().to_lowercase();
        let scale = match unit.as_str() {
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
            "d" | "day" | "days" => 86400.0,
            _ => continue,
        };
        total += number * scale;
        found = true;
    }
    found.then_some(total.round() as u64)
}

/// The network part of [agent]'s entry: its lines mentioning the network.
fn network_shown(shown: &str, agent: &Agent, others: &[&Agent]) -> Vec<String> {
    entry(shown, agent, others).unwrap_or_default().into_iter().filter(|l| l.to_lowercase().contains("network")).map(String::from).collect()
}

/// AGENT-6, AGENT-7, CHAT-10
#[tokio::test]
async fn the_section_lists_every_agent_with_its_settings_as_they_are() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (a, b) = (Agent::random("claude", None, random(7).is_multiple_of(2)), Agent::random("agy", Some(AGY_IDS[random(8) as usize % 3]), random(9).is_multiple_of(2)));
    let mut c = Agent::random("claude", Some("claude-opus-5-5"), false);
    // A whole number of hours, which may show as hours rather than minutes.
    c.time = format!("{}m", 60 * (2 + random(10) % 20));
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
    let when = format!("SAAMBHA_AGENT_REPOS={repos} (`saambha agents` lists: {listed:?}); opened the Agents section");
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
    open_agents(&app).await;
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
    let _turn = ONE_AT_A_TIME.lock().await;
    let empty = repo(&[]);
    let app = App::start("claude", &[("AGENT_REPOS", &empty.path().to_string_lossy())], &[]).await;
    let out = app.cli(&["agents"], &[], None);
    assert!(out.status.success(), "AGENT-6: ran `saambha agents` with SAAMBHA_AGENT_REPOS={}; it failed: {out:?}", empty.path().display());
    let listed = String::from_utf8_lossy(&out.stdout).into_owned();
    let names: Vec<&str> = listed.lines().filter_map(|l| l.split_once(':').map(|(n, _)| n.trim())).filter(|n| !n.is_empty()).collect();
    let when = format!("SAAMBHA_AGENT_REPOS={} holds no agents (`saambha agents` lists {listed:?}); opened the Agents section", empty.path().display());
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

/// The duration reader the AGENT-7 checks use.
#[test]
fn durations_are_read_in_any_units() {
    for (line, seconds) in [("Time: 7h", Some(25_200)), ("Time: 420m", Some(25_200)), ("Time: 1h 30m", Some(5_400)),
        ("Time: 2 hours", Some(7_200)), ("Time: 90 min", Some(5_400)), ("Time: 600s", Some(600)), ("Time: 1.5h", Some(5_400)),
        ("Time: none", None), ("Writes: w3h", None)] {
        assert_eq!(seconds_in(line), seconds, "reading {line:?}");
    }
}
