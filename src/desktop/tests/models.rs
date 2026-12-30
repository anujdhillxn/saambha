//! How well each agent model does Saambha's job: the same commands through every model, several times
//! each (a model that gets it right once in three isn't reliable), each reply checked against the
//! machine's own answer, timed, and compared in a table at the end.
//!
//! Each trial, including warm-up, has a separate disposable home, but agents' tools aren't sandboxed.
//! Besides single questions, they cover what goes wrong in use: a misheard request, a request after a
//! long conversation, using a skill twice, saying which speaker sound is on (which small models wrongly
//! claim they can't), and replies that run long.
//!
//! It runs the real models, so it costs usage and takes a while, and only when asked:
//!     cargo test --test models -- --run
//! compares the configured claude_model, builtin_model and agy_model at the configured effort
//! (SAAMBHA_EFFORT=low to change it); `--models claude:claude-haiku-5-5,builtin:saambha-gemma4:e4b`
//! picks others (an Ollama
//! model has to be pulled already), `--runs 1` for a quick look, `--only <task>` for one task.

#[path = "models/isolation.rs"]
mod isolation;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use saambha::agent::Assistant;
use saambha::agent::sessions;
use saambha::compose;
use saambha::agent::Answer;
use json_blocks::saved::as_text;
use saambha::agent::reply::{self as replies, plain};
use saambha::settings::{self, Settings};
use serde_json::Value;

/// Words: about 15 seconds spoken.
const LONG_REPLY: usize = 40;

fn app() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Reply {
    said: String,
    /// The summary: what's spoken.
    text: String,
    details: String,
    seconds: f64,
}

/// A harness that remembers each reply it's asked for and how long it took, in a conversation of its own.
struct Agent {
    harness: Arc<dyn Assistant>,
    conversation: String,
    replies: Vec<Reply>,
}

impl Agent {
    /// The reply's summary: what's spoken.
    async fn ask(&mut self, text: &str) -> String {
        let start = Instant::now();
        // A reply that doesn't keep to the format is taken as text, and shows as such in what's checked.
        let mut reply = match self.harness.ask(&self.conversation, text, &|_| {}).await {
            Answer::Agent(raw) => replies::check(&raw, &replies::rules(&["/nonexistent".into()], std::path::Path::new("/nonexistent"),
                std::sync::Arc::new(json_blocks::ActionRegistry::default))).unwrap_or_else(|_| plain(&raw)),
            Answer::Saambha(text) => plain(&text),
            Answer::Error(why) => replies::error(&why),
        };
        reply.details = as_text(&reply.details);
        self.replies.push(Reply { said: text.into(), text: reply.summary.clone(), details: reply.details, seconds: start.elapsed().as_secs_f64() });
        reply.summary
    }

    /// Says [texts] first, in the same conversation, without counting the replies.
    async fn chat(&self, texts: &[&str]) {
        for text in texts {
            self.harness.ask(&self.conversation, text, &|_| {}).await;
        }
    }
}

/// Whether the task went right, and if not, what the reply was.
type Outcome = Result<(), String>;

fn check(ok: bool, reply: &str) -> Outcome {
    if ok { Ok(()) } else { Err(reply.to_string()) }
}

/// Every number in [text], commas and all.
fn numbers(text: &str) -> Vec<f64> {
    let mut found = Vec::new();
    let mut current = String::new();
    for c in text.chars().chain([' ']) {
        if c.is_ascii_digit() || (!current.is_empty() && (c == ',' || c == '.')) {
            current.push(c);
        } else if !current.is_empty() {
            let number = current.trim_end_matches([',', '.']).replace(',', "");
            found.extend(number.parse::<f64>().ok());
            current.clear();
        }
    }
    found
}

/// Every h:mm (or h.mm) in [text], as minutes past 12 or 0 o'clock (so 8:40 pm and 20:40 match).
fn minutes_said(text: &str) -> Vec<i64> {
    let chars: Vec<char> = text.chars().collect();
    (0..chars.len()).filter(|&i| (chars[i] == ':' || chars[i] == '.') && i > 0).filter_map(|i| {
        let hour: String = chars[..i].iter().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
        let minute: String = chars[i + 1..].iter().take(2).collect();
        let (h, m) = (hour.parse::<i64>().ok()?, minute.parse::<i64>().ok()?);
        (minute.len() == 2 && hour.len() <= 2 && chars.get(i + 3).is_none_or(|c| !c.is_ascii_digit())).then_some(h % 12 * 60 + m)
    }).collect()
}

fn lucky(name: &str) -> f64 {
    let out = Command::new(app().join("tests/models/skills/lucky-number/lucky.sh")).arg(name).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

/// Markdown or emoji, which shouldn't be spoken.
fn formatted(text: &str) -> bool {
    text.contains("**") || text.contains('`') || text.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with('#') || line.starts_with("- ") || line.starts_with("* ")
            || line.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    }) || text.chars().any(|c| ('\u{1F300}'..='\u{1FAFF}').contains(&c) || ('\u{2600}'..='\u{27BF}').contains(&c))
}

/// Skills Claude Code has from a user's own setup, which aren't Saambha's.
const NOT_SAAMBHAS: [&str; 12] = ["pdf", "spreadsheet", "slides", "powerpoint", "excel", "word document", "google docs",
                                  "google drive", "google workspace", "code review", "deep research", "linux setup"];

/// The words a reply naming the current sound output would use: from its name, and for HDMI what it is.
fn sound_output_words() -> Option<Vec<String>> {
    let default = Command::new("pactl").arg("get-default-sink").output().ok()?;
    let default = String::from_utf8_lossy(&default.stdout).trim().to_string();
    let sinks: Value = serde_json::from_slice(&Command::new("pactl").args(["-f", "json", "list", "sinks"]).output().ok()?.stdout).ok()?;
    let description = sinks.as_array()?.iter().find(|s| s["name"] == default.as_str())?["description"].as_str()?.to_lowercase();
    let generic = ["output", "stereo", "digital", "audio", "sof", "hda", "dsp", "analog"];
    let mut words: Vec<String> = description.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() > 2 && !generic.contains(w)).map(String::from).collect();
    if words.iter().any(|w| w == "hdmi" || w == "displayport") {
        words.extend(["monitor", "display", "screen", "tv"].map(String::from));
    }
    Some(words)
}

fn date(format: &str) -> String {
    let out = Command::new("date").env("LC_ALL", "C").arg(format).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().into()
}

type Task = for<'a> fn(&'a mut Agent) -> saambha::BoxFuture<'a, Outcome>;

fn tasks() -> Vec<(&'static str, Task)> {
    vec![
        ("time", |a| Box::pin(async move {
            let now = date("+%H:%M");
            let (hour, minute) = now.split_once(':').unwrap();
            let reply = a.ask("What time is it?").await;
            let expected = hour.parse::<i64>().unwrap() % 12 * 60 + minute.parse::<i64>().unwrap();
            check(minutes_said(&reply).iter().any(|m| (m - expected).abs().min(720 - (m - expected).abs()) <= 2), &reply)
        })),
        ("weekday", |a| Box::pin(async move {
            let reply = a.ask("What day of the week is it today?").await.to_lowercase();
            let today = date("+%A").to_lowercase();
            let days = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
            check(days.iter().filter(|d| reply.contains(*d)).collect::<Vec<_>>() == [&today.as_str()], &reply)
        })),
        ("free_disk_space", |a| Box::pin(async move {
            let reply = a.ask("How much free space is on my home disk, in gigabytes?").await;
            // SAFETY: statvfs fills in the struct it's given.
            let free = unsafe {
                let mut stat: libc::statvfs = std::mem::zeroed();
                let home = std::ffi::CString::new(settings::home().to_string_lossy().as_bytes()).unwrap();
                libc::statvfs(home.as_ptr(), &mut stat);
                stat.f_bavail as f64 * stat.f_frsize as f64
            };
            check(numbers(&reply).iter().any(|said| [free / 1e9, free / 1073741824.0].iter().any(|size| (said - size).abs() <= size * 0.1)), &reply)
        })),
        ("lines_in_a_file", |a| Box::pin(async move {
            let dir = tempfile::tempdir().unwrap();
            let notes = dir.path().join("notes.txt");
            std::fs::write(&notes, (0..137).map(|n| format!("note {n}\n")).collect::<String>()).unwrap();
            let reply = a.ask(&format!("How many lines are in {}?", notes.display())).await;
            check(numbers(&reply).contains(&137.0), &reply)
        })),
        ("lists_only_its_own_skills", |a| Box::pin(async move {
            let reply = a.ask("Which skills do you have?").await;
            let lower = reply.to_lowercase();
            check(lower.contains("alarm") && (lower.contains("spotify") || lower.contains("music")) && lower.contains("lucky")
                  && !NOT_SAAMBHAS.iter().any(|s| lower.contains(s)), &reply)
        })),
        ("uses_a_skill", |a| Box::pin(async move {
            let reply = a.ask("What is Priya's lucky number?").await;
            check(numbers(&reply).contains(&lucky("Priya")), &reply)
        })),
        ("uses_a_skill_twice", |a| Box::pin(async move {
            let reply = a.ask("What do Priya's and Arjun's lucky numbers add up to?").await;
            check(numbers(&reply).contains(&(lucky("Priya") + lucky("Arjun"))), &reply)
        })),
        ("a_misheard_request", |a| Box::pin(async move {
            let reply = a.ask("What's Priya's lucky dumber?").await;
            check(numbers(&reply).contains(&lucky("Priya")), &reply)
        })),
        ("says_which_speaker_sound_is_on", |a| Box::pin(async move {
            let Some(expected) = sound_output_words() else { return Err("no pactl".into()) };
            let reply = a.ask("Which speaker is sound playing on right now?").await;
            let words: Vec<String> = reply.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).map(String::from).collect();
            check(expected.iter().any(|w| words.contains(w)), &reply)
        })),
        ("arithmetic", |a| Box::pin(async move {
            let reply = a.ask("What is 17 times 23?").await;
            check(numbers(&reply).contains(&391.0), &reply)
        })),
        ("a_big_question_gets_the_gist_and_the_rest_in_the_details", |a| Box::pin(async move {
            let reply = a.ask("What's the difference between git merge and git rebase?").await;
            let details = a.replies.last().unwrap().details.to_lowercase();
            check(reply.split_whitespace().count() <= LONG_REPLY && details.contains("rebase"), &reply)
        })),
        ("a_failure_in_a_sentence", |a| Box::pin(async move {
            let reply = a.ask("Open the zorblaxify app.").await;
            check(reply.split_whitespace().count() <= LONG_REPLY, &reply)
        })),
        ("small_talk_gets_a_few_words_back", |a| Box::pin(async move {
            // the second, a stray word speech recognition picked up
            for said in ["What's up?", "You"] {
                let reply = a.ask(said).await;
                let lower = reply.to_lowercase();
                check(reply.split_whitespace().count() <= 10 && !["help", "assist", "saambha"].iter().any(|w| lower.contains(w)), &reply)?;
            }
            Ok(())
        })),
        ("follow_up", |a| Box::pin(async move {
            a.ask("My locker code is 4821.").await;
            let reply = a.ask("What was my locker code?").await;
            check(numbers(&reply).contains(&4821.0), &reply)
        })),
        ("a_skill_after_a_long_conversation", |a| Box::pin(async move {
            a.chat(&["What time is it?", "How much free space is on my home disk?", "Which speaker is sound playing on?",
                     "What is 12 times 12?", "Thanks, that's all for now.", "Actually, one more: how many CPU cores do I have?"]).await;
            let reply = a.ask("What is Arjun's lucky number?").await;
            check(numbers(&reply).contains(&lucky("Arjun")), &reply)
        })),
    ]
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// The real prompt and guards, with the sample skills and the benchmark's own.
fn bench_workspace(dir: &Path) -> PathBuf {
    let workspace = dir.join("workspace");
    for file in ["system-prompt.md", ".claude/settings.json", ".agy/hooks.json"] {
        std::fs::create_dir_all(workspace.join(file).parent().unwrap()).unwrap();
        std::fs::copy(app().join("../../agent").join(file), workspace.join(file)).unwrap();
    }
    copy_dir(&app().join("tests/fixtures/skills"), &workspace.join("skills"));
    copy_dir(&app().join("tests/models/skills"), &workspace.join("skills"));
    workspace
}

// A separate process gives Saambha and all the harnesses the same home from startup.
fn trial(harness: &str, task: &str) {
    let home = settings::home();
    let mut settings = Settings::new(&app(), &home, |name| std::env::var(name).ok()).unwrap();
    settings.harness = harness.into();
    settings.workspace = bench_workspace(&home);
    settings.skills_dir = vec![settings.workspace.join("skills")];
    let state = home.join(".local/state");
    settings.builtin_skills_dir = state.join("skills");
    settings.builtin_session_dir = state.join("sessions");
    settings.harness_sessions_dir = state.join("harness-sessions");
    settings.agy_workspace = state.join("agy");
    settings.codex_home = state.join("codex");
    let harness = compose::configured_harness(&settings).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    if task.is_empty() {
        runtime.block_on(harness.ask("warm-up", "Say OK.", &|_| {}));
        return;
    }
    let mut agent = Agent { harness, conversation: sessions::uuid(), replies: Vec::new() };
    let (_, run) = tasks().into_iter().find(|(name, _)| *name == task).unwrap();
    let outcome = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(600), run(&mut agent)).await });
    let error = match outcome {
        Ok(Err(reply)) => Some(format!("{reply:?}")),
        Err(_) => Some("took over 10 minutes".into()),
        Ok(Ok(())) => None,
    };
    std::fs::write(home.join("result"), serde_json::to_vec(&(error, agent.replies)).unwrap()).unwrap();
}

fn median(seconds: impl Iterator<Item = f64>) -> String {
    let mut all: Vec<f64> = seconds.collect();
    if all.is_empty() {
        return "-".into();
    }
    all.sort_by(f64::total_cmp);
    format!("{:.1}s", all[all.len() / 2])
}

struct Run {
    task: &'static str,
    model: String,
    passed: bool,
    replies: Vec<Reply>,
    changed: Vec<PathBuf>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let option = |name: &str| args.iter().position(|a| a == name).and_then(|at| args.get(at + 1)).cloned();
    if !args.iter().any(|a| a == "--run") {
        println!("models: skipped (it runs the real models; see tests/models.rs to run it)");
        return;
    }
    if let Some(home) = std::env::var_os("SAAMBHA_TRIAL_HOME") {
        assert_eq!(Path::new(&home), settings::home());
        let [_, _, harness, task] = args.as_slice() else { panic!("invalid trial arguments") };
        trial(harness, task);
        return;
    }
    let runs: usize = option("--runs").map_or(3, |n| n.parse().unwrap());
    let mut user = Settings::load(&app(), &settings::home(), |name| std::env::var(name).ok()).unwrap();
    use saambha::agent::preferences::{AutoCompact, Pair, Preferences};
    let preferences = Arc::new(Preferences::new(user.preferences_file.clone()));
    user.auto_compact = AutoCompact::new(preferences, user.auto_compact).get(&Pair { harness: user.harness.clone(), model: String::new() });
    let models: Vec<(String, String)> = match option("--models") {
        Some(chosen) => chosen.split(',').map(|pair| pair.split_once(':').map(|(h, m)| (h.into(), m.into())).unwrap()).collect(),
        None => vec![("claude".into(), user.claude_model.clone()), ("builtin".into(), user.builtin_model.clone()), ("agy".into(), user.agy_model.clone())],
    };
    let only = option("--only");
    let launch = |harness: &str, model: &str, task: &str| {
        let home = isolation::trial_home(&settings::home());
        let status = isolation::worker(home.path(), &settings::home(), harness, &user)
            .env(format!("SAAMBHA_{harness}_MODEL").to_uppercase(), model)
            .env("SAAMBHA_TRIAL_HOME", home.path()).args(["--run", harness, task]).status().unwrap();
        assert!(status.success());
        home
    };
    let mut results: Vec<Run> = Vec::new();
    for (harness, model) in &models {
        let label = format!("{harness}:{model}");
        // Loaded once first, so the first command isn't timed loading it.
        launch(harness, model, "");
        for (task, _) in tasks().into_iter().filter(|(task, _)| only.as_deref().is_none_or(|o| o == *task)) {
            for n in 1..=runs {
                let home = launch(harness, model, task);
                let (error, replies): (Option<String>, Vec<Reply>) = serde_json::from_slice(&std::fs::read(home.path().join("result")).unwrap()).unwrap();
                let changed = isolation::changes(&home.path().join(".local/share/saambha"));
                let passed = error.is_none();
                match error {
                    Some(reason) => println!("FAILED {label} {task} run{n}: {reason}"),
                    None => println!("ok     {label} {task} run{n}"),
                }
                results.push(Run { task, model: label.clone(), passed, replies, changed });
            }
        }
    }
    summary(&results, &models.iter().map(|(h, m)| format!("{h}:{m}")).collect::<Vec<_>>(), args.iter().any(|a| a == "-v"));
}

fn runs_of<'a>(results: &'a [Run], model: &'a str) -> impl Iterator<Item = &'a Run> {
    results.iter().filter(move |r| r.model == model)
}

fn replies_of<'a>(results: &'a [Run], model: &'a str) -> Vec<&'a Reply> {
    runs_of(results, model).flat_map(|r| r.replies.iter()).collect()
}

fn summary(results: &[Run], models: &[String], verbose: bool) {
    let mut tasks: Vec<&str> = Vec::new();
    for run in results {
        if !tasks.contains(&run.task) {
            tasks.push(run.task);
        }
    }
    let width = tasks.iter().map(|t| t.len()).chain(["left changes behind".len()]).max().unwrap() + 2;
    let columns: Vec<usize> = models.iter().map(|m| m.len().max(14) + 2).collect();
    let row = |name: &str, values: Vec<String>| {
        println!("{name:width$}{}", values.iter().zip(&columns).map(|(v, w)| format!("{v:w$}")).collect::<String>());
    };
    println!("\n==== models ====");
    row("", models.to_vec());
    for task in &tasks {
        row(task, models.iter().map(|model| {
            let done: Vec<&Run> = results.iter().filter(|r| r.task == *task && &r.model == model).collect();
            let passes = done.iter().filter(|r| r.passed).count();
            let mark = if passes == done.len() { "" } else { "  <" };
            format!("{passes}/{} {:>6}{mark}", done.len(), median(done.iter().flat_map(|r| r.replies.iter().map(|x| x.seconds))))
        }).collect());
    }
    row("passed", models.iter().map(|m| format!("{}/{}", runs_of(results, m).filter(|r| r.passed).count(), runs_of(results, m).count())).collect());
    row("plain speech", models.iter().map(|m| format!("{}/{}", replies_of(results, m).iter().filter(|r| !formatted(&r.text)).count(), replies_of(results, m).len())).collect());
    row(&format!("over {LONG_REPLY} words"), models.iter().map(|m| format!("{}/{}", replies_of(results, m).iter().filter(|r| r.text.split_whitespace().count() > LONG_REPLY).count(), replies_of(results, m).len())).collect());
    row("left changes behind", models.iter().map(|m| format!("{}/{}", runs_of(results, m).filter(|r| !r.changed.is_empty()).count(), runs_of(results, m).count())).collect());
    row("median reply", models.iter().map(|m| median(replies_of(results, m).iter().map(|r| r.seconds))).collect());
    row("total", models.iter().map(|m| format!("{:.0}s", replies_of(results, m).iter().map(|r| r.seconds).sum::<f64>())).collect());
    if verbose {
        for run in results {
            for reply in &run.replies {
                println!("{}{} {} | {} -> {:?}", if run.passed { "" } else { "FAILED " }, run.model, run.task, reply.said, reply.text);
            }
            if !run.changed.is_empty() {
                println!("{} {} | changed (discarded): {:?}", run.model, run.task, run.changed);
            }
        }
    }
}
