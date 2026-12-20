//! Skills directories (specs/skills.md SKILL-1..4), from the outside. Each run's skills are read from what
//! the harness is given: the fake codex (support/codex) logs the text of every file in its CODEX_HOME; the
//! fake agy logs the skill folders in its workspace's .agents/skills. Skill names, texts and folders are
//! fresh each run; directories are configured in preferences.json's advanced.skills_dir, with
//! SAAMBHA_SKILLS_DIR unset.
//! Needs a desktop session (or xvfb-run) with its accessibility bus.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use serde_json::{Value, json};
use support::{App, fake_codex, prepare_work};

const PREFERENCES: &str = ".local/share/saambha/preferences.json";
const CODEX_HOME: &str = ".local/share/saambha/codex";

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..8).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// Writes skill [name] with [text] as its SKILL.md into [dir].
fn put_skill(dir: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(dir.join(name)).unwrap();
    std::fs::write(dir.join(name).join("SKILL.md"), text).unwrap();
}

fn skill_text(name: &str) -> String {
    format!("---\nname: {name}\ndescription: {}\n---\nSkill {} {}.\n", word(), word(), word())
}

fn set_skills_dir(home: &Path, value: Value) {
    let path = home.join(PREFERENCES);
    let mut prefs = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({"harness": null, "effort": null, "models": {}, "conversations": {}}));
    prefs["advanced"]["skills_dir"] = value;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(&prefs).unwrap()).unwrap();
}

fn codex_runs(home: &Path) -> Vec<Value> {
    std::fs::read_to_string(home.join(CODEX_HOME).join("codex_calls.jsonl")).unwrap_or_default()
        .lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Types [text] in a new conversation (or the open one with [fresh] false) and hands back the text of
/// the files the codex run it starts was given.
async fn codex_files(app: &App, text: &str, fresh: bool, did: &str) -> String {
    let home = app.work.path();
    let before = codex_runs(home).len();
    if fresh {
        app.click_dot().await;
        app.click("New conversation").await;
    }
    app.type_in_chat(text).await;
    assert!(app.until(did, async || codex_runs(home).len() > before).await,
        "{did}; typed {text:?}; expected a codex run; log: {}", app.file("saambha.log"));
    codex_runs(home)[before]["files"].as_str().unwrap_or("").to_string()
}

fn codex_extra() -> [(&'static str, String); 2] {
    [("CODEX_BIN", fake_codex()), ("SKILLS_DIR", String::new())]
}

async fn start_codex(work: tempfile::TempDir) -> App {
    let extra = codex_extra();
    let extra: Vec<(&str, &str)> = extra.iter().map(|(n, v)| (*n, v.as_str())).collect();
    App::start_with_files(work, "codex", &extra).await
}

/// SKILL-4, SKILL-3: with no skills directory configured, a run still carries the built-in saambha-agents skill.
#[tokio::test]
async fn saambha_agents_ships_built_in() {
    let app = start_codex(prepare_work(&[])).await;
    let did = "SKILL-4: SAAMBHA_HARNESS=codex, no advanced.skills_dir, no SAAMBHA_SKILLS_DIR";
    let files = codex_files(&app, &word(), true, did).await;
    assert!(files.contains("saambha-agents"),
        "{did}; expected the run given the built-in skill saambha-agents (agent/skills/saambha-agents/SKILL.md); CODEX_HOME's files hold: {files:?}");
}

/// SKILL-1, SKILL-2: advanced.skills_dir as an array of `/` and `~/` paths, one missing: every existing one's
/// skills reach the run alongside the built-in ones, the missing one ignored; of a skill name in two
/// directories, the later one wins, and a user skill named saambha-agents overrides the built-in one.
#[tokio::test]
async fn configured_directories_merge_in_order() {
    let work = prepare_work(&[]);
    let home = work.path().to_path_buf();
    let (first, second) = (format!("skills-{}", word()), format!("skills-{}", word()));
    let (only_first, only_second, shared) = (word(), word(), word());
    let (only_first_text, only_second_text) = (skill_text(&only_first), skill_text(&only_second));
    let (shared_early, shared_late, agents_override) = (skill_text(&shared), skill_text(&shared), skill_text("saambha-agents"));
    put_skill(&home.join(&first), &only_first, &only_first_text);
    put_skill(&home.join(&first), &shared, &shared_early);
    put_skill(&home.join(&second), &only_second, &only_second_text);
    put_skill(&home.join(&second), &shared, &shared_late);
    put_skill(&home.join(&second), "saambha-agents", &agents_override);
    let missing = format!("/nonexistent-{}", word());
    let dirs = json!([home.join(&first).to_string_lossy(), missing, format!("~/{second}")]);
    set_skills_dir(&home, dirs.clone());
    let app = start_codex(work).await;
    let did = format!("SKILL-1: advanced.skills_dir {dirs} (the second missing; HOME {}), skill {only_first} and {shared} in the first, {only_second}, {shared} and saambha-agents in the last", home.display());
    let files = codex_files(&app, &word(), true, &did).await;
    for (what, text) in [(&only_first, &only_first_text), (&only_second, &only_second_text)] {
        assert!(files.contains(text.trim()), "SKILL-1: {did}; expected the run given skill {what}, {text:?}; CODEX_HOME's files hold: {files:?}");
    }
    assert!(files.contains(shared_late.trim()) && !files.contains(shared_early.trim()),
        "SKILL-2: {did}; expected {shared} from the later directory ({shared_late:?}) only, not the earlier's ({shared_early:?}); CODEX_HOME's files hold: {files:?}");
    assert!(files.contains(agents_override.trim()),
        "SKILL-2: {did}; expected the user's saambha-agents ({agents_override:?}) to override the built-in one; CODEX_HOME's files hold: {files:?}");
}

/// SKILL-1, SKILL-3: advanced.skills_dir as a single path string; a skill added, updated or removed there
/// shows in the next run, in the same conversation.
#[tokio::test]
async fn each_run_sees_the_directory_as_it_is() {
    let work = prepare_work(&[]);
    let dir = work.path().join(format!("skills-{}", word()));
    let (kept, gone, added) = (word(), word(), word());
    let (kept_text, gone_text) = (skill_text(&kept), skill_text(&gone));
    put_skill(&dir, &kept, &kept_text);
    put_skill(&dir, &gone, &gone_text);
    set_skills_dir(work.path(), json!(dir.to_string_lossy()));
    let app = start_codex(work).await;
    let did = format!("SKILL-1: advanced.skills_dir {:?} (a string) holding skills {kept} and {gone}", dir.display());
    let files = codex_files(&app, &word(), true, &did).await;
    for (name, text) in [(&kept, &kept_text), (&gone, &gone_text)] {
        assert!(files.contains(text.trim()), "SKILL-1: {did}; expected the run given skill {name}, {text:?}; CODEX_HOME's files hold: {files:?}");
    }

    let (kept_new, added_text) = (skill_text(&kept), skill_text(&added));
    put_skill(&dir, &kept, &kept_new);
    put_skill(&dir, &added, &added_text);
    std::fs::remove_dir_all(dir.join(&gone)).unwrap();
    let did = format!("SKILL-3: {did}; after a run, updated {kept}, added {added}, removed {gone}");
    let files = codex_files(&app, &word(), false, &did).await;
    assert!(files.contains(kept_new.trim()) && !files.contains(kept_text.trim()),
        "{did}; expected the next run given {kept} as updated ({kept_new:?}), not as before; CODEX_HOME's files hold: {files:?}");
    assert!(files.contains(added_text.trim()), "{did}; expected the next run given the added {added} ({added_text:?}); CODEX_HOME's files hold: {files:?}");
    assert!(!files.contains(gone_text.trim()), "{did}; expected the next run without the removed {gone}; CODEX_HOME's files hold: {files:?}");
}

/// SKILL-3, SKILL-4: the agy harness gets the merged set too: the built-in saambha-agents and a configured skill.
#[tokio::test]
async fn agy_gets_the_merged_skills() {
    let work = prepare_work(&[]);
    let dir = work.path().join(format!("skills-{}", word()));
    let mine = word();
    put_skill(&dir, &mine, &skill_text(&mine));
    set_skills_dir(work.path(), json!([dir.to_string_lossy()]));
    let app = App::start_with_files(work, "agy", &[("SKILLS_DIR", "")]).await;
    let did = format!("SKILL-3: SAAMBHA_HARNESS=agy, advanced.skills_dir [{:?}] holding skill {mine}", dir.display());
    app.click_dot().await;
    app.click("New conversation").await;
    let text = word();
    app.type_in_chat(&text).await;
    let skills = async || app.file("agy/agy_calls.jsonl").lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|c| c["input"].as_str().is_some_and(|p| p.contains(&text)))
        .map(|c| c["skills"].clone()).next_back();
    assert!(app.until(&did, async || skills().await.is_some()).await, "{did}; typed {text:?}; expected an agy run; log: {}", app.file("saambha.log"));
    let given = skills().await.unwrap();
    let has = |name: &str| given.as_array().is_some_and(|a| a.iter().any(|s| s == name));
    assert!(has(&mine) && has("saambha-agents"),
        "{did}; typed {text:?}; expected agy's .agents/skills to hold {mine} and the built-in saambha-agents; it held {given}");
}

