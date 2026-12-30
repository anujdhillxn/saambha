//! The command line's side of the API: each `saambha <command> ...` as the request it makes to the running
//! Saambha, and what it prints of the answer (specs/command.md, CMD-9).

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::artifacts::Asked;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

pub const USAGE: &str = "Usage: saambha [--setting-name value ...] [server | settings | listen | command <run | get | delete> ... | status | \
stop [--id <id>] | reset | restart [--setting-name value ...] | watch [--conversation <id>] [--cwd <dir>] <command> | agents | \
artifacts <list | get | set | refresh | delete> ...]";

pub struct Request {
    pub method: &'static str,
    pub path: String,
    pub body: Option<Value>,
    pub shown: fn(&Value) -> String,
}

impl Request {
    fn plain(method: &'static str, path: &str) -> Request {
        Request { method, path: path.into(), body: None, shown: raw }
    }
}

pub struct Caller {
    /// None outside a conversation: only an agent's commands run in one.
    pub conversation: Option<String>,
    pub cwd: PathBuf,
}

pub fn request(args: &[String], from: &Caller) -> Result<Request, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    Ok(match words[..] {
        ["command", "run", ..] => {
            let Run { body, json } = run(&args[2..])?;
            let shown = if json { raw } else if body["async"] == true { started } else { replied };
            Request { method: "POST", path: "command".into(), body: Some(body), shown }
        }
        ["command", "get", id] => Request::plain("GET", &command(id)),
        ["command", "delete", id] => Request::plain("DELETE", &command(id)),
        ["status"] => Request::plain("GET", "status"),
        ["reset"] => Request::plain("POST", "reset"),
        ["stop"] => Request::plain("POST", "stop"),
        ["stop", ..] => {
            let (flags, rest) = flags(&args[1..], &["id"], &[])?;
            let ([(_, id)], []) = (&flags[..], rest) else { return Err("Usage: saambha stop [--id <id>]".into()) };
            Request { body: Some(json!({ "id": id })), ..Request::plain("POST", "stop") }
        }
        ["restart", ..] => {
            let flags = &args[1..];
            if let Some(stray) = crate::settings::from_args(flags)?.rest.first() {
                return Err(format!("restart takes only --setting-name value flags, not {stray:?}"));
            }
            Request { body: Some(json!({ "args": flags })), shown: |_| "Saambha restarts once it's idle.".into(), ..Request::plain("POST", "restart") }
        }
        ["watch", ..] => watch(&args[1..], from)?,
        ["agents"] => Request { shown: agents, ..Request::plain("GET", "agents") },
        ["artifacts", ..] => artifacts(Asked::new(&args[1..])?)?,
        _ => return Err(USAGE.into()),
    })
}

const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

fn command(id: &str) -> String {
    format!("command/{}", utf8_percent_encode(id, ESCAPED))
}

pub struct Run {
    pub body: Value,
    json: bool,
}

const TEXTS: [&str; 12] = ["agent", "conversation", "parent", "task", "speak", "harness", "model", "effort", "system-prompt",
                           "max-turns", "tools", "mcp-servers"];
const SWITCHES: [&str; 7] = ["async", "raw", "history", "ui", "interrupt-speech", "typed", "json"];

pub fn run(args: &[String]) -> Result<Run, String> {
    let (flags, words) = flags(args, &TEXTS, &SWITCHES)?;
    let text = words.join(" ");
    if text.trim().is_empty() {
        return Err("Say what to run: saambha command run [flags] [--] <text>".into());
    }
    let mut run = Run { body: json!({ "text": text, "typed": true, "speak": "none" }), json: false };
    for (flag, value) in flags {
        let value = match flag {
            "json" => {
                run.json = value == "true";
                continue;
            }
            _ if SWITCHES.contains(&flag) => json!(value == "true"),
            "max-turns" => json!(value.parse::<u32>().map_err(|_| format!("--max-turns needs a whole number, not {value:?}"))?),
            "tools" => value.split(',').map(str::trim).filter(|tool| !tool.is_empty()).collect(),
            "mcp-servers" => {
                let given = match value.strip_prefix('@') {
                    Some(file) => std::fs::read_to_string(file).map_err(|e| format!("Can't read --mcp-servers from {file}: {e}"))?,
                    None => value,
                };
                serde_json::from_str(&given).map_err(|e| format!("--mcp-servers isn't JSON: {e}"))?
            }
            _ => json!(value),
        };
        run.body[flag.replace('-', "_")] = value;
    }
    Ok(run)
}

type Flags = Vec<(&'static str, String)>;

/// Flags end at a `--` or the first word that isn't one, so a command's own flags aren't taken for ours. A
/// switch takes the next word only if that's true or false, as it can stand alone.
fn flags<'a>(args: &'a [String], texts: &[&'static str], switches: &[&'static str]) -> Result<(Flags, &'a [String]), String> {
    let (mut flags, mut rest) = (Vec::new(), args);
    while let Some(arg) = rest.first().and_then(|arg| arg.strip_prefix("--")) {
        rest = &rest[1..];
        if arg.is_empty() {
            break;
        }
        let (name, mut value) = arg.split_once('=').map_or((arg, None), |(name, value)| (name, Some(value.to_string())));
        let known = |names: &[&'static str]| names.iter().find(|known| **known == name).copied();
        let next = rest.first().cloned();
        let flag = if let Some(switch) = known(switches) {
            if value.is_none() && next.as_ref().is_some_and(|next| next == "true" || next == "false") {
                (value, rest) = (next, &rest[1..]);
            }
            if value.as_ref().is_some_and(|value| value != "true" && value != "false") {
                return Err(format!("--{name} is true or false"));
            }
            value.get_or_insert("true".into());
            switch
        } else if let Some(text) = known(texts) {
            if value.is_none() && next.is_some() {
                (value, rest) = (next, &rest[1..]);
            }
            text
        } else {
            let all = switches.iter().chain(texts).map(|flag| format!("--{flag}")).collect::<Vec<_>>().join(", ");
            return Err(format!("There's no flag --{name}: there are {all}"));
        };
        flags.push((flag, value.ok_or_else(|| format!("--{name} needs a value"))?));
    }
    Ok((flags, rest))
}

fn watch(args: &[String], from: &Caller) -> Result<Request, String> {
    let (flags, words) = flags(args, &["conversation", "cwd"], &[])?;
    let given = |name: &str| flags.iter().rev().find(|(flag, _)| *flag == name).map(|(_, value)| value.clone());
    let conversation = given("conversation").or_else(|| from.conversation.clone()).filter(|conversation| !conversation.is_empty())
        .ok_or("Run it in a conversation, or give one with --conversation: its output comes back there.")?;
    if words.is_empty() {
        return Err("Say what to watch: saambha watch [--conversation <id>] [--cwd <dir>] <command>".into());
    }
    let cwd = given("cwd").map_or_else(|| from.cwd.clone(), |dir| from.cwd.join(dir));
    Ok(Request {
        body: Some(json!({ "command": words.join(" "), "conversation": conversation, "cwd": cwd })),
        shown: |reply| format!("Watching in the background (id {}): its exit status and output will come back to the conversation.", reply["id"]),
        ..Request::plain("POST", "watch")
    })
}

fn artifacts(asked: Asked) -> Result<Request, String> {
    let at = |slug: &str| format!("artifacts/{slug}");
    Ok(match asked {
        Asked::List => Request::plain("GET", "artifacts"),
        Asked::Get { slug, version: None } => Request::plain("GET", &at(&slug)),
        Asked::Get { slug, version: Some(version) } => Request::plain("GET", &format!("{}/versions/{version}", at(&slug))),
        Asked::Refresh { slug } => Request::plain("POST", &format!("{}/refresh", at(&slug))),
        Asked::Delete { slug } => Request::plain("DELETE", &at(&slug)),
        Asked::Set { slug, title, subtitle, data, file } => {
            let read = |what: &str, file: Option<String>| -> Result<Value, String> {
                let text = file.as_ref().map_or_else(|| std::io::read_to_string(std::io::stdin()), std::fs::read_to_string);
                text.map_err(|e| e.to_string()).and_then(|text| serde_json::from_str(&text).map_err(|e| format!("it isn't JSON: {e}")))
                    .map_err(|why| format!("Can't read the artifact's {what} from {}: {why}", file.as_deref().unwrap_or("the input")))
            };
            let data = data.map_or_else(|| Ok(json!({})), |file| read("data", Some(file)))?;
            let body = json!({ "title": title, "subtitle": subtitle, "body": read("body", file)?, "data": data });
            Request { body: Some(body), ..Request::plain("PUT", &at(&slug)) }
        }
    })
}

fn raw(reply: &Value) -> String {
    format!("{reply:#}")
}

fn replied(reply: &Value) -> String {
    let field = |name: &str| reply[name].as_str().filter(|text| !text.is_empty()).map(String::from);
    let conversation = field("conversation").map(|conversation| {
        let files: Vec<&str> = reply["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let changes = field("branch").map_or("It changed nothing.".into(), |branch| format!("Branch: {branch}\nFiles: {}", files.join(", ")));
        format!("Conversation: {conversation}\n{changes}")
    });
    [field("text"), field("details"), conversation].into_iter().flatten().collect::<Vec<_>>().join("\n\n")
}

fn started(reply: &Value) -> String {
    let line = |label: &str, name: &str| reply[name].as_str().map(|value| format!("{label}: {value}"));
    [line("Run", "id"), line("Conversation", "conversation")].into_iter().flatten().collect::<Vec<_>>().join("\n")
}

fn agents(reply: &Value) -> String {
    let line = |agent: &Value| format!("{}: {}", agent["name"].as_str().unwrap_or_default(), agent["description"].as_str().unwrap_or_default());
    reply.as_array().into_iter().flatten().map(line).collect::<Vec<_>>().join("\n")
}

pub struct Client {
    pub ca: PathBuf,
    pub port: u16,
}

impl Client {
    /// Without a time limit, as giving up on a command stops its run.
    pub fn send(&self, request: &Request) -> Result<Value, String> {
        let mut curl = Command::new("curl");
        curl.args(["-sS", "--connect-timeout", "10", "-X", request.method, "--cacert"]).arg(&self.ca);
        if request.body.is_some() {
            // On its input, as one argument can't be as long as a body.
            curl.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
        }
        curl.arg(format!("https://127.0.0.1:{}/{}", self.port, request.path)).stdin(Stdio::piped()).stdout(Stdio::piped());
        let out = curl.spawn().and_then(|mut curl| {
            // A curl that can't connect may not read it: its exit status says so.
            let _ = curl.stdin.take().expect("piped").write_all(request.body.as_ref().map(Value::to_string).unwrap_or_default().as_bytes());
            curl.wait_with_output()
        });
        let reply = out.ok().filter(|out| out.status.success()).and_then(|out| serde_json::from_slice::<Value>(&out.stdout).ok())
            .ok_or("Couldn't reach Saambha: is it running?")?;
        match reply.get("detail").and_then(Value::as_str) {
            Some(why) => Err(why.into()),
            None => Ok(reply),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(args: &[&str]) -> Result<Request, String> {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        request(&args, &Caller { conversation: Some("c1".into()), cwd: "/work".into() })
    }

    fn made(args: &[&str]) -> (&'static str, String, Value) {
        let Request { method, path, body, .. } = asked(args).unwrap_or_else(|why| panic!("{args:?}: {why}"));
        (method, path, body.unwrap_or_default())
    }

    fn body_of(flags: &[&str]) -> Value {
        made(&[&["command", "run"], flags].concat()).2
    }

    // CMD-9
    #[test]
    fn a_command_is_typed_and_unspoken_unless_told_otherwise() {
        assert_eq!(made(&["command", "run", "play", "music"]), ("POST", "command".into(), json!({"text": "play music", "typed": true, "speak": "none"})));
        assert_eq!(body_of(&["--typed", "false", "--speak=desktop", "hi"]), json!({"text": "hi", "typed": false, "speak": "desktop"}));
    }

    // CMD-9, SUBTASK-1, SUBTASK-4, TASK-6
    #[test]
    fn each_flag_sets_the_field_of_its_name() {
        let base = |more: Value| {
            let mut body = json!({"text": "Go on", "typed": true, "speak": "none"});
            body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            body
        };
        for (flags, sets) in [
            (&["--async", "--parent", "p", "--agent=coder"][..], json!({"async": true, "parent": "p", "agent": "coder"})),
            (&["--async", "true", "--conversation", "c", "--raw=false"], json!({"async": true, "conversation": "c", "raw": false})),
            (&["--task", "jobs", "--history", "false", "--ui=false", "--interrupt-speech", "false"], json!({"task": "jobs", "history": false, "ui": false, "interrupt_speech": false})),
            (&["--harness", "agy", "--model", "m", "--effort", "low", "--system-prompt", "--terse"], json!({"harness": "agy", "model": "m", "effort": "low", "system_prompt": "--terse"})),
            (&["--max-turns", "3", "--tools", "bash, read", "--mcp-servers", r#"{"x": {"url": "https://a"}}"#], json!({"max_turns": 3, "tools": ["bash", "read"], "mcp_servers": {"x": {"url": "https://a"}}})),
            (&["--tools", ""], json!({"tools": []})),
            (&["--tools="], json!({"tools": []})),
            (&["--json"], json!({})),
        ] {
            assert_eq!(body_of(&[flags, &["Go", "on"]].concat()), base(sets), "{flags:?}");
        }
    }

    #[test]
    fn the_text_starts_at_the_first_word_or_after_two_dashes() {
        assert_eq!(body_of(&["Fix", "--model", "x"])["text"], "Fix --model x");
        assert_eq!(body_of(&["--raw", "--", "--model", "x"]), json!({"text": "--model x", "raw": true, "typed": true, "speak": "none"}));
        assert_eq!(body_of(&["--raw", "--", "true"])["text"], "true");
    }

    #[test]
    fn mcp_servers_can_be_in_a_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), r#"{"x": {"command": "mcp"}}"#).unwrap();

        assert_eq!(body_of(&["--mcp-servers", &format!("@{}", file.path().display()), "hi"])["mcp_servers"], json!({"x": {"command": "mcp"}}));
    }

    // CMD-9, ART-2
    #[test]
    fn each_endpoint_has_its_command() {
        for (args, method, path, body) in [
            (&["command", "get", "run-1"][..], "GET", "command/run-1", Value::Null),
            (&["command", "delete", "no such/run"], "DELETE", "command/no%20such%2Frun", Value::Null),
            (&["status"], "GET", "status", Value::Null),
            (&["stop"], "POST", "stop", Value::Null),
            (&["stop", "--id", "run-1"], "POST", "stop", json!({"id": "run-1"})),
            (&["reset"], "POST", "reset", Value::Null),
            (&["restart", "--port", "9000"], "POST", "restart", json!({"args": ["--port", "9000"]})),
            (&["agents"], "GET", "agents", Value::Null),
            (&["artifacts", "list"], "GET", "artifacts", Value::Null),
            (&["artifacts", "get", "a", "--version", "2"], "GET", "artifacts/a/versions/2", Value::Null),
            (&["artifacts", "refresh", "a"], "POST", "artifacts/a/refresh", Value::Null),
            (&["artifacts", "delete", "a"], "DELETE", "artifacts/a", Value::Null),
        ] {
            assert_eq!(made(args), (method, path.to_string(), body), "{args:?}");
        }
    }

    // WATCH-1
    #[test]
    fn a_watch_is_for_the_conversation_and_folder_its_run_in_unless_told_others() {
        assert_eq!(made(&["watch", "gh", "pr", "checks", "--watch"]).2, json!({"command": "gh pr checks --watch", "conversation": "c1", "cwd": "/work"}));
        assert_eq!(made(&["watch", "--conversation", "c2", "--cwd=sub", "true"]).2, json!({"command": "true", "conversation": "c2", "cwd": "/work/sub"}));
        let outside = Caller { conversation: None, cwd: "/work".into() };
        assert!(request(&["watch".into(), "true".into()], &outside).is_err());
        assert!(request(&["watch".into(), "--conversation=c2".into(), "true".into()], &outside).is_ok());
    }

    // CMD-9
    #[test]
    fn wrong_arguments_say_what_is_wrong() {
        for (args, why) in [
            (&["command", "run"][..], "Say what to run"), (&["command", "run", "--raw"], "Say what to run"), (&["command", "run", "--raw", "true"], "Say what to run"),
            (&["command", "run", "--colour", "red", "Paint"], "no flag --colour"), (&["command", "run", "--id", "x", "hi"], "no flag --id"),
            (&["command", "run", "--agent"], "--agent needs a value"),
            (&["command", "run", "--async=maybe", "hi"], "--async is true or false"), (&["command", "run", "--max-turns", "few", "hi"], "--max-turns"),
            (&["command", "run", "--mcp-servers", "{", "hi"], "--mcp-servers isn't JSON"), (&["command", "run", "--mcp-servers", "@/no/such", "hi"], "/no/such"),
            (&["command", "get"], "Usage"), (&["command"], "Usage"), (&["status", "--port"], "Usage"), (&["stop", "run-1"], "Usage"), (&["stop", "--all"], "no flag --all"),
            (&["watch"], "Say what to watch"), (&["watch", "--id", "3", "true"], "no flag --id"), (&["restart", "now"], "\"now\""), (&["restart", "--port"], "--port needs a value"),
            (&["ask", "hi"], "Usage"), (&["task", "jobs", "hi"], "Usage"), (&["subtask", "hi"], "Usage"), (&["continue", "c", "hi"], "Usage"), (&["artifact", "list"], "Usage"),
        ] {
            let wrong = asked(args).err().unwrap_or_else(|| panic!("{args:?} is taken"));
            assert!(wrong.contains(why), "{args:?}: {wrong}");
        }
    }

    // CMD-9
    #[test]
    fn whats_printed_of_a_command_is_its_reply_or_how_to_follow_it() {
        let shown = |args: &[&str], reply: Value| (asked(&[&["command", "run"], args].concat()).unwrap().shown)(&reply);
        assert_eq!(shown(&["hi"], json!({"input": "hi", "text": "Hello.", "details": "More.", "ui": null, "next": ""})), "Hello.\n\nMore.");
        let agents = json!({"input": "hi", "text": "done", "conversation": "c", "branch": "agents/a/c", "files": ["a.rs", "b.rs"]});
        assert_eq!(shown(&["--agent=a", "hi"], agents.clone()), "done\n\nConversation: c\nBranch: agents/a/c\nFiles: a.rs, b.rs");
        assert_eq!(shown(&["--agent=a", "hi"], json!({"text": "done", "conversation": "c", "branch": null, "files": []})), "done\n\nConversation: c\nIt changed nothing.");
        assert_eq!(shown(&["--async", "hi"], json!({"id": "run-1", "conversation": "c"})), "Run: run-1\nConversation: c");
        assert_eq!(shown(&["--async", "hi"], json!({"id": "run-1"})), "Run: run-1");
        assert_eq!(serde_json::from_str::<Value>(&shown(&["--json", "hi"], agents.clone())).unwrap(), agents);
    }
}
