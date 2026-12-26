//! The actions skills declare in their SKILL.md's frontmatter, for a reply's components to trigger as
//! "<skill>.<action>":
//!
//! ```yaml
//! actions:
//!   mark: ["python3", "mark.py"]
//! ```
//!
//! Each is a program and a script in the skill's folder, with any arguments after, given what triggered
//! it as JSON on its input.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use json_blocks::ActionRegistry;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use yaml_rust2::{Yaml, YamlLoader};

use crate::agent::SkillsDirs;
use crate::streams::{OnLine, Script};

/// The most of what a failed action says that's shown.
const WHY_CHARS: usize = 200;
/// In the environment of a stream's processes, which one's they are.
const STREAM: &str = "SAAMBHA_STREAM";

/// An action a skill declares.
struct Action {
    name: String,
    command: Vec<String>,
    folder: PathBuf,
}

/// The actions of [skills] (each skill's folder by its name), each stopped if it takes over [timeout].
/// One whose script isn't a file in its skill's folder isn't among them.
pub fn registry(skills: &BTreeMap<OsString, PathBuf>, timeout: Duration) -> ActionRegistry {
    let mut registry = ActionRegistry::default();
    for Action { name, command, folder } in actions(skills) {
        registry.register(name.clone(), Box::new(move |given| {
            let (name, command, folder) = (name.clone(), command.clone(), folder.clone());
            Box::pin(async move { run(&name, &command, &folder, given.to_string().as_bytes(), timeout).await })
        }));
    }
    registry
}

fn actions(skills: &BTreeMap<OsString, PathBuf>) -> Vec<Action> {
    let mut actions = Vec::new();
    for (skill, folder) in skills {
        let text = std::fs::read_to_string(folder.join("SKILL.md")).unwrap_or_default();
        for (action, command) in declared(&text) {
            let name = format!("{}.{action}", skill.to_string_lossy());
            let Some(command) = within(command, folder) else {
                log::debug!("Leaving out the action {name}: its script isn't a file in {}", folder.display());
                continue;
            };
            actions.push(Action { name, command, folder: folder.clone() });
        }
    }
    actions
}

/// The action [name] of the [skills], as they are each time it's run, run as a stream (ART-11).
pub struct Streamed {
    pub skills: SkillsDirs,
    pub name: String,
    pub given: serde_json::Value,
}

impl Script for Streamed {
    fn run<'a>(&'a self, on_line: OnLine<'a>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let action = actions(&self.skills.skills()).into_iter().find(|action| action.name == self.name);
            let action = action.ok_or_else(|| format!("no skill has the action {}", self.name))?;
            stream(&action, self.given.to_string().as_bytes(), on_line).await
        })
    }
}

/// Runs [action], given [input], till it ends, telling [on_line] of each line it prints that isn't empty: why it
/// failed, if it does. Every process it starts ends with it, and as this is dropped.
async fn stream(action: &Action, input: &[u8], on_line: OnLine<'_>) -> Result<(), String> {
    static STARTED: AtomicU64 = AtomicU64::new(0);
    let Action { name, command, folder } = action;
    log::info!("{name}: streaming {command:?}");
    let marked = Marked(format!("{STREAM}={}-{}", std::process::id(), STARTED.fetch_add(1, Ordering::Relaxed)));
    let mut child = tokio::process::Command::new(&command[0]).args(&command[1..]).current_dir(folder).envs(marked.0.split_once('='))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn().map_err(|e| {
            log::warn!("{name} couldn't run: {e}");
            format!("it couldn't run: {e}")
        })?;
    let mut stdin = child.stdin.take().expect("piped");
    let (stdout, stderr) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let give = async move {
        // It needn't read it.
        let _ = stdin.write_all(input).await;
    };
    let mut said = None;
    let mut hear = |line: &[u8]| said = Some(shortened(&String::from_utf8_lossy(line)));
    let ended = async {
        let status = child.wait().await;
        // What it leaves running would hold its output open.
        marked.kill();
        status
    };
    let (_, (), (), status) = tokio::join!(give, lines(stdout, on_line), lines(stderr, &mut hear), ended);
    let status = status.map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    let why = said.unwrap_or_else(|| status.to_string());
    log::warn!("{name} failed ({status}): {why}");
    Err(why)
}

/// Tells [on_line] of each line of [output] that isn't empty.
async fn lines(output: impl tokio::io::AsyncRead + Unpin, on_line: OnLine<'_>) {
    let (mut output, mut line) = (BufReader::new(output), Vec::new());
    while output.read_until(b'\n', &mut line).await.is_ok_and(|read| read > 0) {
        if !line.trim_ascii().is_empty() {
            on_line(line.trim_ascii());
        }
        line.clear();
    }
}

/// The processes with this in their environment, which one passes on to those it starts, whatever group or
/// session they're in: all killed as this is dropped.
struct Marked(String);

impl Marked {
    fn kill(&self) {
        let mut killed = std::collections::HashSet::new();
        loop {
            // Again till there are none, as one can start another meanwhile.
            let found: Vec<i32> = std::fs::read_dir("/proc").into_iter().flatten().flatten()
                .filter_map(|process| process.file_name().to_str()?.parse().ok())
                .filter(|process| !killed.contains(process) && self.is_on(*process)).collect();
            if found.is_empty() {
                return;
            }
            for process in found {
                // SAFETY: a plain syscall; the process may have ended already, which is fine.
                unsafe { libc::kill(process, libc::SIGKILL) };
                killed.insert(process);
            }
        }
    }

    fn is_on(&self, process: i32) -> bool {
        std::fs::read(format!("/proc/{process}/environ")).is_ok_and(|environment| environment.split(|byte| *byte == 0).any(|variable| variable == self.0.as_bytes()))
    }
}

impl Drop for Marked {
    fn drop(&mut self) {
        self.kill();
    }
}

fn shortened(line: &str) -> String {
    line.trim().chars().take(WHY_CHARS).collect()
}

/// The commands under "actions" in the frontmatter of [text], a SKILL.md, by their names. Only that part
/// is read as YAML, as the rest is often written loosely ("description: Alarms: set them").
fn declared(text: &str) -> Vec<(String, Vec<String>)> {
    let Some((head, _)) = crate::frontmatter::split(text) else { return Vec::new() };
    let mut lines = head.lines().skip_while(|line| !line.starts_with("actions:"));
    let Some(first) = lines.next() else { return Vec::new() };
    let rest = lines.take_while(|line| line.is_empty() || line.starts_with([' ', '\t', '#']));
    let yaml = std::iter::once(first).chain(rest).collect::<Vec<_>>().join("\n");
    let documents = match YamlLoader::load_from_str(&yaml) {
        Ok(documents) => documents,
        Err(e) => {
            log::warn!("A skill's actions aren't valid YAML: {e}");
            return Vec::new();
        }
    };
    let Some(actions) = documents.first().and_then(|document| document["actions"].as_hash()) else { return Vec::new() };
    actions.iter().filter_map(|(name, command)| {
        Some((scalar(name)?, command.as_vec()?.iter().map(scalar).collect::<Option<_>>()?))
    }).collect()
}

fn scalar(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(text) | Yaml::Real(text) => Some(text.clone()),
        Yaml::Integer(number) => Some(number.to_string()),
        Yaml::Boolean(yes) => Some(yes.to_string()),
        _ => None,
    }
}

fn within(mut command: Vec<String>, folder: &Path) -> Option<Vec<String>> {
    let script = command.get_mut(1)?;
    let path = std::fs::canonicalize(folder.join(&*script)).ok()?;
    if !path.is_file() || !path.starts_with(std::fs::canonicalize(folder).ok()?) {
        return None;
    }
    *script = path.to_str()?.to_string();
    Some(command)
}

async fn run(what: &str, command: &[String], folder: &Path, input: &[u8], timeout: Duration) -> Result<String, String> {
    log::info!("{what}: running {command:?}");
    let run = async {
        let mut child = tokio::process::Command::new(&command[0]).args(&command[1..]).current_dir(folder)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn()?;
        let mut stdin = child.stdin.take().expect("piped");
        // It needn't read it: then writing fails, once it's done.
        let _ = stdin.write_all(input).await;
        drop(stdin);
        child.wait_with_output().await
    };
    match tokio::time::timeout(timeout, run).await {
        Ok(Ok(out)) if out.status.success() => {
            let printed = String::from_utf8_lossy(&out.stdout).trim().to_string();
            log::debug!("{what}: {printed}");
            Ok(printed)
        }
        Ok(Ok(out)) => {
            let said = String::from_utf8_lossy(&out.stderr);
            log::warn!("{what} failed ({}): {}", out.status, said.trim());
            // Its last line is what went wrong, after any traceback.
            let why = said.lines().rfind(|line| !line.trim().is_empty()).map(shortened);
            Err(why.unwrap_or_else(|| out.status.to_string()))
        }
        Ok(Err(e)) => {
            log::warn!("{what} couldn't run: {e}");
            Err(format!("it couldn't run: {e}"))
        }
        Err(_) => {
            log::warn!("{what} took over {}s, stopped it", timeout.as_secs());
            Err(format!("it took over {}s", timeout.as_secs()))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::agent::SkillsDirs;

    /// The skill [name] in [dir], with [actions] in its frontmatter and a mark.sh that writes its input,
    /// after its folder's name and its arguments, to out.
    fn skill(dir: &Path, name: &str, actions: &str) -> PathBuf {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("SKILL.md"), format!("---\nname: {name}\ndescription: Says: hi\n{actions}\n---\nactions:\n  body: [sh, mark.sh]\n")).unwrap();
        std::fs::write(folder.join("mark.sh"), "{ pwd; echo \"$@\"; cat; } > out\n").unwrap();
        folder
    }

    fn registered(dirs: &[&Path], name: &str) -> bool {
        registry(&SkillsDirs::new(dirs[0].into(), dirs[1..].iter().map(PathBuf::from).collect()).skills(), Duration::from_secs(5))
            .dispatch(name, json!({})).is_some()
    }

    // SKILL-5
    #[tokio::test]
    async fn an_action_runs_its_script_in_its_skills_folder_with_what_its_given() {
        let dir = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(dir.path()).unwrap().join("jobs");
        skill(dir.path(), "jobs", "actions:\n  # marks one\n  mark: [\"sh\", \"mark.sh\", --count, 2]\n\n  block:\n    - sh\n    - ./mark.sh\nlicense: MIT");
        let skills = SkillsDirs::new(dir.path().into(), Vec::new()).skills();
        let given = json!({"action": "jobs.mark", "inputs": {"name": "Ada"}, "source": {}});

        registry(&skills, Duration::from_secs(5)).dispatch("jobs.mark", given.clone()).unwrap().await.unwrap();

        let out = std::fs::read_to_string(folder.join("out")).unwrap();
        let mut lines = out.lines();
        assert_eq!((lines.next(), lines.next()), (folder.to_str(), Some("--count 2")));
        assert_eq!(serde_json::from_str::<serde_json::Value>(lines.next().unwrap()).unwrap(), given);
        assert!(registered(&[dir.path()], "jobs.block"));
        for name in ["jobs", "mark", "jobs.license", "jobs.body", "jobs.actions"] {
            assert!(!registered(&[dir.path()], name), "{name}");
        }
    }

    #[test]
    fn a_script_outside_the_skill_or_missing_isnt_registered() {
        let dir = tempfile::tempdir().unwrap();
        skill(dir.path(), "other", "");
        let folder = skill(dir.path(), "jobs", "actions: {flow: [sh, mark.sh], whole: [sh, WHOLE], up: [sh, ../other/mark.sh], etc: [sh, /etc/passwd],\
            linked: [sh, linked.sh], gone: [sh, gone.sh], code: [sh, -c, ls], none: [sh], folder: [sh, .], text: mark.sh}");
        std::os::unix::fs::symlink(dir.path().join("other/mark.sh"), folder.join("linked.sh")).unwrap();
        let text = std::fs::read_to_string(folder.join("SKILL.md")).unwrap();
        std::fs::write(folder.join("SKILL.md"), text.replace("WHOLE", folder.join("mark.sh").to_str().unwrap())).unwrap();

        for (action, there) in [("flow", true), ("whole", true), ("up", false), ("etc", false), ("linked", false), ("gone", false),
                                ("code", false), ("none", false), ("folder", false), ("text", false)] {
            assert_eq!(registered(&[dir.path()], &format!("jobs.{action}")), there, "{action}");
        }
        skill(dir.path(), "jobs", "actions: [unclosed");
        assert!(!registered(&[dir.path()], "jobs.flow"));
    }

    /// What saambha-agents' "prs" gives for [given], with this gh.
    async fn prs(gh: &str, given: &str) -> (Result<serde_json::Value, String>, String) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("gh"), format!("#!/bin/sh\necho \"$@\" >> {}/asked\n{gh}", dir.path().display())).unwrap();
        let skills = dir.path().join("skills");
        crate::agent::write_builtin_skills(&skills).unwrap();
        let skill = &skills.join("saambha-agents");
        let command = within(declared(&std::fs::read_to_string(skill.join("SKILL.md")).unwrap()).into_iter().find(|(name, _)| name == "prs").unwrap().1, skill).unwrap();
        let path = format!("PATH={}:{}", dir.path().display(), std::env::var("PATH").unwrap());
        let with_gh: Vec<String> = ["sh", "-c", "chmod +x \"$0/gh\"; exec env \"$@\"", dir.path().to_str().unwrap(), &path].map(String::from).into_iter().chain(command).collect();
        let printed = run("prs", &with_gh, skill, given.as_bytes(), Duration::from_secs(20)).await;
        (printed.map(|printed| serde_json::from_str(&printed).unwrap()), std::fs::read_to_string(dir.path().join("asked")).unwrap_or_default())
    }

    // SKILL-6
    #[tokio::test]
    async fn prs_lists_the_agents_pull_requests_once_each_the_latest_first() {
        let pr = |number: u64, updated: &str, checks: serde_json::Value| json!({"number": number, "title": format!("PR {number}"), "url": format!("https://x/{number}"),
            "createdAt": "2026-12-01T10:00:00Z", "updatedAt": updated, "additions": 12, "deletions": 3, "statusCheckRollup": checks});
        let bugs = json!([pr(1, "2026-12-02T00:00:00Z", json!([{"status": "COMPLETED", "conclusion": "SUCCESS"}, {"state": "SUCCESS"}])),
                          pr(2, "2026-12-05T00:00:00Z", json!([{"status": "IN_PROGRESS", "conclusion": ""}, {"status": "COMPLETED", "conclusion": "SUCCESS"}]))]);
        let cleanups = json!([pr(3, "2026-12-04T00:00:00Z", json!([{"status": "IN_PROGRESS", "conclusion": ""}, {"status": "COMPLETED", "conclusion": "FAILURE"}])),
                              pr(1, "2026-12-02T00:00:00Z", json!([])), pr(4, "2026-12-03T00:00:00Z", json!([]))]);
        let gh = format!("case \"$*\" in *'--label bug'*) echo '{bugs}';; *'--label cleanup'*) echo '{cleanups}';; esac");

        let (printed, asked) = prs(&gh, r#"{"state": "closed"}"#).await;

        let printed = printed.unwrap();
        let of = |field: &str| printed.as_array().unwrap().iter().map(|pr| pr[field].clone()).collect::<serde_json::Value>();
        assert_eq!((of("number"), of("checks")), (json!([2, 3, 4, 1]), json!(["running", "failed", "none", "passed"])));
        assert_eq!(of("kind"), json!(["Bug hunt", "Code cleanup", "Code cleanup", "Bug hunt"]));
        assert_eq!(printed[0], json!({"number": 2, "title": "PR 2", "link": "https://x/2", "kind": "Bug hunt", "opened": "2026-12-01", "changes": "+12 −3", "checks": "running"}));
        assert!(asked.lines().count() == 2 && asked.lines().all(|line| line.contains("--state closed") && line.contains("is:unmerged") && line.contains("--limit 50")), "{asked}");
        assert!(!prs(&gh, r#"{"state": "merged"}"#).await.1.contains("is:unmerged"));
        assert!(prs("echo offline >&2; exit 1", r#"{"state": "open"}"#).await.0.is_err());
        assert!(prs(&gh, r#"{"state": "lost"}"#).await.0.unwrap_err().contains("isn't one of"));
    }

    // SKILL-2, SKILL-3
    #[test]
    fn a_later_folders_skill_has_its_own_actions_only() {
        let (builtin, mine) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        skill(builtin.path(), "jobs", "actions:\n  old: [sh, mark.sh]");
        assert!(registered(&[builtin.path(), mine.path()], "jobs.old"));

        skill(mine.path(), "jobs", "actions:\n  new: [sh, mark.sh]");

        assert!(registered(&[builtin.path(), mine.path()], "jobs.new"));
        assert!(!registered(&[builtin.path(), mine.path()], "jobs.old"));
    }

    // ART-8, ART-9
    #[tokio::test]
    async fn an_action_gives_what_it_prints_or_why_it_failed() {
        let dir = tempfile::tempdir().unwrap();
        let ran = async |script: &str| {
            std::fs::write(dir.path().join("a.sh"), script).unwrap();
            run("a", &["sh".into(), "a.sh".into()], dir.path(), b"{}", Duration::from_millis(500)).await
        };
        assert_eq!(ran("echo '[1]'; echo noise >&2").await, Ok("[1]".into()));
        assert_eq!(ran("echo Traceback >&2; echo 'No network' >&2; echo >&2; exit 1").await, Err("No network".into()));
        assert!(ran("exit 3").await.unwrap_err().contains('3'));
        assert!(ran("sleep 5").await.unwrap_err().contains("took over"));
    }

    /// Runs [script] as a stream in [dir]: the lines it printed, and how it ended.
    async fn streamed(dir: &Path, script: &str) -> (Vec<String>, Result<(), String>) {
        std::fs::write(dir.join("a.sh"), script).unwrap();
        let action = Action { name: "a".into(), command: vec!["sh".into(), "a.sh".into()], folder: dir.into() };
        let mut printed = Vec::new();
        let ended = stream(&action, br#"{"of": 1}"#, &mut |line| printed.push(String::from_utf8_lossy(line).into_owned())).await;
        (printed, ended)
    }

    fn runs(process: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{}/stat", process.trim())).is_ok_and(|stat| !stat.contains(") Z "))
    }

    // ART-11, ART-13
    #[tokio::test]
    async fn a_stream_tells_of_each_line_and_how_it_ended() {
        let dir = tempfile::tempdir().unwrap();
        let lines = |lines: &[&str]| lines.iter().map(|line| line.to_string()).collect::<Vec<_>>();
        assert_eq!(streamed(dir.path(), "cat; echo; echo; echo '  '; echo noise >&2; printf '[1]\r\n2'").await, (lines(&[r#"{"of": 1}"#, "[1]", "2"]), Ok(())));
        assert_eq!(streamed(dir.path(), "echo 1; echo Traceback >&2; echo 'No network' >&2; echo >&2; exit 1").await, (lines(&["1"]), Err("No network".into())));
        assert!(streamed(dir.path(), "exit 3").await.1.unwrap_err().contains('3'));
        assert_eq!(streamed(dir.path(), "exec <&-; echo 1; exec >&-; sleep 0.1; exit 0").await, (lines(&["1"]), Ok(())));
    }

    // ART-11
    #[tokio::test]
    async fn a_stream_ends_with_every_process_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let starts = "sleep 300 & echo $!; setsid sh -c 'echo $$; exec sleep 300' & (setsid sh -c 'echo $$; exec timeout 300 sleep 300' &)\n";
        let (left, ended) = tokio::time::timeout(Duration::from_secs(5), streamed(dir.path(), &format!("{starts}sleep 0.3"))).await.expect("it to end");
        assert!(left.len() == 3 && ended.is_ok() && !left.iter().any(|process| runs(process)), "{left:?}");

        std::fs::write(dir.path().join("a.sh"), format!("{starts}wait")).unwrap();
        let action = Action { name: "a".into(), command: vec!["sh".into(), "a.sh".into()], folder: dir.path().into() };
        let mut started = Vec::new();
        let mut collect = |line: &[u8]| started.push(String::from_utf8_lossy(line).into_owned());
        assert!(tokio::time::timeout(Duration::from_millis(500), stream(&action, b"{}", &mut collect)).await.is_err());
        assert_eq!(started.len(), 3);
        for _ in 0..100 {
            if !started.iter().any(|process| runs(process)) { return; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("some of {started:?} still run");
    }

    // ART-11
    #[test]
    fn a_stream_ends_with_the_runtime_its_on() {
        let dir = tempfile::tempdir().unwrap();
        skill(dir.path(), "jobs", "actions:\n  watch: [sh, watch.sh]");
        std::fs::write(dir.path().join("jobs/watch.sh"), "echo $$ > next; mv next pid; sleep 300\n").unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let script = Streamed { skills: SkillsDirs::new(dir.path().into(), Vec::new()), name: "jobs.watch".into(), given: json!({}) };
        let _stream = crate::streams::Stream::start(script, runtime.handle());
        let pid = dir.path().join("jobs/pid");
        while !pid.exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(runtime);
        assert!(!runs(&std::fs::read_to_string(pid).unwrap()));
    }

    #[tokio::test]
    async fn a_script_that_reads_nothing_still_runs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.sh"), "exec <&-; sleep 0.1; touch ran\n").unwrap();

        run("a", &["sh".into(), "a.sh".into()], dir.path(), &vec![b' '; 1 << 20], Duration::from_secs(5)).await.unwrap();

        assert!(dir.path().join("ran").exists());
    }
}
