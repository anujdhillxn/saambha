//! The command line's side of the API: each `saambha <command> ...` as the request it makes to the running
//! Saambha, and what it prints of the answer (specs/command.md, CMD-9).

use std::io::{BufRead, BufReader, Write};
use std::ops::ControlFlow;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};

pub const USAGE: &str = "\
Usage: saambha [--setting-name value ...] [<command>]

Without a command it runs Saambha. The commands:
  server                              run without the dot and chat panel
  settings [--json]                   the settings, as shell variables
  listen                              start recording, or stop and send it
  commands run [flags] [--] <text> | get <id> | delete <id>
  status
  events                              the status, now and as it changes
  open <id> | close | stop
  restart [--setting-name value ...]
  waiting steer <id> | delete <id>
  speech pause | resume | stop
  conversations list | get <id> | delete <id> | stop <id> | branch <id> [--before <n>] | compact <id>
                picks <id> [--harness <h>] [--model <m>] [--effort <e>]
                exchanges <id> [--before <n> | --after <n> | --from <n> [--to <n>]] [--limit <n>]
                check <id> <exchange> --path <csv> --done <true|false>
                choose <id> <exchange> --path <csv> <choice> ...
                refill <id> <exchange> --path <csv> <json|@file>
  picks [--harness <h>] [--model <m>] [--effort <e>]
  watches list | start [--conversation <id>] [--cwd <dir>] <command> | delete <id>
  tasks list | get <name> | delete <name> | run <name>
        add <name> --schedule <expr> (--prompt <text> [--agent <agent>] | --exec <cmd> [--cwd <dir>])
            [--description <text>] [--on <true|false>] [--catch-up <true|false>]
        set <name> [--on <true|false>] [--schedule <expr>] [--description <text>] [--prompt <text>] [--exec <cmd>]
            [--agent <agent|none>] [--cwd <dir|none>] [--catch-up <true|false>]
  agents
  artifacts list | get <slug> [--version <n>] | refresh <slug> | delete <slug> [--version <n>] | restore <slug> <version>
            set <slug> --title <title> [--subtitle <subtitle>] [--data <file>] [<file>]
            chats <slug> [new | select <id> | attach <id>]
  harnesses list [--probe] | models <name> [--all]
            set-model <name> <model> [--effort <e|none>] [--auto-compact <f|none>] [--hidden <true|false>]
  preferences get
              set [--auto-compact <f>] [--role-new-chats <harness:model>] [--role-titles <harness:model|none>]
                  [--role-tasks <harness:model|none>] [--voice-disabled <true|false>] [--microphone <name>]
                  [--speaker <name>] [--voice-model <path|none>] [--skills-dir <paths>] [--agent-timeout <secs>]
  actions run <name> [<json|@file>]
  providers list | run <name> [<json|@file>] | stream <name> [<json|@file>]
  refs get <path> | stream <path>
  logs get [--offset <n>] | stream [--offset <n>]
All but server take --json, to print the answer as JSON.";

pub struct Request {
    pub method: &'static str,
    pub path: String,
    pub body: Option<Value>,
    /// Of a stream, what's printed of each event's data, line ends included.
    pub shown: fn(&Value) -> String,
    /// Whether it's answered with events, till it's over.
    pub streams: bool,
}

impl Request {
    pub fn new(method: &'static str, path: String) -> Request {
        Request { method, path, body: None, shown: raw, streams: false }
    }

    /// One answered with events, each a line of JSON.
    fn stream(method: &'static str, path: String) -> Request {
        Request { shown: |data| format!("{data}\n"), streams: true, ..Request::new(method, path) }
    }

    fn with(self, body: Value) -> Request {
        Request { body: Some(body), ..self }
    }

    fn showing(self, shown: fn(&Value) -> String) -> Request {
        Request { shown, ..self }
    }
}

pub struct Caller {
    /// None outside a conversation: only an agent's commands run in one.
    pub conversation: Option<String>,
    pub cwd: PathBuf,
}

/// A command's name, then what it does with the rest: some do more than one thing, by the word after.
pub fn request(args: &[String], from: &Caller) -> Result<Request, String> {
    let Some((command, rest)) = args.split_first() else { return Err(USAGE.into()) };
    match command.as_str() {
        "commands" => commands(rest),
        "conversations" => conversations(rest),
        "watches" => watches(rest, from),
        "tasks" => tasks(rest, from),
        "artifacts" => artifacts(rest),
        "harnesses" => harnesses(rest),
        "preferences" => preferences(rest, from),
        "restart" => restart(rest),
        "picks" => {
            let given = Given::read(rest, &PICKS, &[])?;
            given.words(command, [])?;
            Ok(match given.texts(&PICKS) {
                picks if picks.is_empty() => Request { shown: |reply| raw(&reply["new_picks"]), ..Request::new("GET", at(&["status"])) },
                picks => Request::new("PATCH", at(&["picks"])).with(picks.into()),
            })
        }
        "logs" => {
            let given = Given::read(rest, &["offset"], &[])?;
            let query = given.query(&["offset"]);
            Ok(match given.words(command, [(); 1])? {
                ["get"] => given.shown(Request::new("GET", at(&["logs"]) + &query), |reply| text_of(reply).trim_end_matches('\n').into()),
                ["stream"] => given.shown(Request::stream("GET", at(&["logs", "stream"]) + &query), |data| text_of(data).into()),
                _ => return Err(usage(command)),
            })
        }
        _ => {
            let given = Given::read(rest, &[], &[])?;
            let words: Vec<&str> = given.words.iter().map(String::as_str).collect();
            Ok(match (command.as_str(), &words[..]) {
                ("status", []) => Request::new("GET", at(&["status"])),
                ("events", []) => Request::stream("GET", at(&["events"])),
                ("settings", []) => Request::new("GET", at(&["settings"])),
                ("agents", []) => given.shown(Request::new("GET", at(&["agents"])), agents),
                ("open", [id]) => Request::new("PUT", at(&["open"])).with(json!({ "conversation": id })),
                ("close", []) => Request::new("DELETE", at(&["open"])),
                ("stop", []) => Request::new("POST", at(&["stop"])),
                ("waiting", ["steer", id]) => Request::new("POST", at(&["waiting", id, "steer"])),
                ("waiting", ["delete", id]) => Request::new("DELETE", at(&["waiting", id])),
                ("speech", ["pause"]) => Request::new("PATCH", at(&["speech"])).with(json!({ "paused": true })),
                ("speech", ["resume"]) => Request::new("PATCH", at(&["speech"])).with(json!({ "paused": false })),
                ("speech", ["stop"]) => Request::new("DELETE", at(&["speech"])),
                ("actions" | "providers", ["run", name]) => Request::new("POST", at(&[command, name])).with(json!({})),
                ("actions" | "providers", ["run", name, body]) => Request::new("POST", at(&[command, name])).with(json_or_file("What it's given", body)?),
                ("providers", ["list"]) => Request::new("GET", at(&["providers"])),
                ("providers", ["stream", name]) => Request::stream("POST", at(&[command, name, "stream"])).with(json!({})),
                ("providers", ["stream", name, body]) => Request::stream("POST", at(&[command, name, "stream"])).with(json_or_file("What it's given", body)?),
                ("refs", ["get", path]) => Request::new("GET", at(&["refs"]) + &path_query(from, path)),
                ("refs", ["stream", path]) => Request::stream("GET", at(&["refs", "stream"]) + &path_query(from, path)),
                _ => return Err(usage(command)),
            })
        }
    }
}

const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

pub(crate) fn escaped(text: &str) -> String {
    utf8_percent_encode(text, ESCAPED).to_string()
}

/// The path of [parts], each escaped. curl takes "." and ".." out of a path as it is, so they're no part.
pub(crate) fn at(parts: &[&str]) -> String {
    parts.iter().map(|part| escaped(part)).collect::<Vec<_>>().join("/")
}

/// The query for the file at [path], as [from] sees it.
fn path_query(from: &Caller, path: &str) -> String {
    format!("?path={}", escaped(&from.cwd.join(path).to_string_lossy()))
}

/// How [command] is used, from USAGE: all of it if it's no command.
fn usage(command: &str) -> String {
    let mut lines = USAGE.lines().skip_while(|line| !line.strip_prefix("  ").is_some_and(|line| line.split(' ').any(|word| word == command) && !line.starts_with(' ')));
    let Some(first) = lines.next() else { return format!("There's no command {command:?}.\n{USAGE}") };
    let more = lines.take_while(|line| line.starts_with("   "));
    format!("Usage: saambha {}", std::iter::once(first).chain(more).map(str::trim).collect::<Vec<_>>().join("\n               "))
}

/// The value [text] of the flag [name].
fn parsed<T: FromStr>(name: &str, text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("--{name} can't be {text:?}"))
}

/// [value], JSON itself or, after an @, the file it's in; [what] names it.
fn json_or_file(what: &str, value: &str) -> Result<Value, String> {
    let given = match value.strip_prefix('@') {
        Some(file) => std::fs::read_to_string(file).map_err(|e| format!("Can't read {what} from {file}: {e}"))?,
        None => value.into(),
    };
    serde_json::from_str(&given).map_err(|e| format!("{what} isn't JSON: {e}"))
}

type Flags = Vec<(&'static str, String)>;

/// Takes the flag [args] start with, if they do: its name and value. A switch takes the next word only if that's
/// true or false, as it can stand alone, as --json always does.
fn flag(args: &mut &[String], texts: &[&'static str], switches: &[&'static str]) -> Result<Option<(&'static str, String)>, String> {
    let Some(arg) = args.first().and_then(|arg| arg.strip_prefix("--")).filter(|arg| !arg.is_empty()) else { return Ok(None) };
    *args = &args[1..];
    let (name, mut value) = arg.split_once('=').map_or((arg, None), |(name, value)| (name, Some(value.to_string())));
    let known = |names: &[&'static str]| names.iter().find(|known| **known == name).copied();
    let next = args.first().cloned();
    let flag = if let Some(switch) = known(switches).or_else(|| known(&["json"])) {
        if value.is_none() && switch != "json" && next.as_ref().is_some_and(|next| next == "true" || next == "false") {
            (value, *args) = (next, &args[1..]);
        }
        if value.as_ref().is_some_and(|value| value != "true" && value != "false") {
            return Err(format!("--{name} is true or false"));
        }
        value.get_or_insert("true".into());
        switch
    } else if let Some(text) = known(texts) {
        if value.is_none() && next.is_some() {
            (value, *args) = (next, &args[1..]);
        }
        text
    } else {
        let all = switches.iter().chain(texts).chain(&["json"]).map(|flag| format!("--{flag}")).collect::<Vec<_>>().join(", ");
        return Err(format!("There's no flag --{name}: there are {all}"));
    };
    Ok(Some((flag, value.ok_or_else(|| format!("--{name} needs a value"))?)))
}

/// What a command is given: its flags, and the words that aren't.
struct Given {
    flags: Flags,
    words: Vec<String>,
}

impl Given {
    /// The flags are [texts], which take a value, and [switches], anywhere before a `--`.
    fn read(mut args: &[String], texts: &[&'static str], switches: &[&'static str]) -> Result<Given, String> {
        let mut given = Given { flags: Vec::new(), words: Vec::new() };
        loop {
            if let Some(flag) = flag(&mut args, texts, switches)? {
                given.flags.push(flag);
                continue;
            }
            let Some((word, rest)) = args.split_first() else { return Ok(given) };
            args = rest;
            if word == "--" {
                given.words.extend_from_slice(args);
                return Ok(given);
            }
            given.words.push(word.clone());
        }
    }

    /// As read, but the flags end at the first word too, so a command's own aren't taken for ours.
    fn leading(mut args: &[String], texts: &[&'static str], switches: &[&'static str]) -> Result<Given, String> {
        let mut flags = Vec::new();
        while let Some(flag) = flag(&mut args, texts, switches)? {
            flags.push(flag);
        }
        let words = if args.first().is_some_and(|arg| arg == "--") { &args[1..] } else { args };
        Ok(Given { flags, words: words.to_vec() })
    }

    /// The [N] words given to [command], if that's how many there are.
    fn words<const N: usize>(&self, command: &str, _: [(); N]) -> Result<[&str; N], String> {
        self.words.iter().map(String::as_str).collect::<Vec<_>>().try_into().map_err(|_| usage(command))
    }

    /// The value of the flag [name], the last one given.
    fn get(&self, name: &str) -> Option<&str> {
        self.flags.iter().rev().find(|(flag, _)| *flag == name).map(|(_, value)| value.as_str())
    }

    fn need(&self, name: &str) -> Result<&str, String> {
        self.get(name).ok_or_else(|| format!("Give --{name}"))
    }

    fn json(&self) -> bool {
        self.get("json") == Some("true")
    }

    /// [request], its answer printed as [shown] says unless it's asked for as JSON.
    fn shown(&self, request: Request, shown: fn(&Value) -> String) -> Request {
        if self.json() { request } else { request.showing(shown) }
    }

    /// Those of [names] given, as fields.
    fn texts(&self, names: &[&str]) -> Map<String, Value> {
        names.iter().filter_map(|name| Some((name.to_string(), json!(self.get(name)?)))).collect()
    }

    /// Those of [names] given, as a query, "" if none is.
    fn query(&self, names: &[&str]) -> String {
        let pairs: Vec<String> = names.iter().filter_map(|name| Some(format!("{name}={}", escaped(self.get(name)?)))).collect();
        if pairs.is_empty() { String::new() } else { format!("?{}", pairs.join("&")) }
    }
}

const PICKS: [&str; 3] = ["harness", "model", "effort"];

fn commands(args: &[String]) -> Result<Request, String> {
    if args.first().is_some_and(|word| word == "run") {
        let Run { body, json } = run(&args[1..])?;
        let shown = if json { raw } else if body["async"] == true { started } else { replied };
        return Ok(Request::new("POST", at(&["commands"])).with(body).showing(shown));
    }
    let given = Given::read(args, &[], &[])?;
    match given.words("commands", [(); 2])? {
        ["get", id] => Ok(Request::new("GET", at(&["commands", id]))),
        ["delete", id] => Ok(Request::new("DELETE", at(&["commands", id]))),
        _ => Err(usage("commands")),
    }
}

struct Run {
    body: Value,
    json: bool,
}

const RUN_TEXTS: [&str; 13] = ["agent", "conversation", "parent", "task", "artifact", "speak", "harness", "model", "effort", "system-prompt",
                               "max-turns", "tools", "mcp-servers"];
const RUN_SWITCHES: [&str; 6] = ["async", "raw", "history", "ui", "interrupt-speech", "typed"];

fn run(args: &[String]) -> Result<Run, String> {
    let given = Given::leading(args, &RUN_TEXTS, &RUN_SWITCHES)?;
    let text = given.words.join(" ");
    if text.trim().is_empty() {
        return Err("Say what to run: saambha commands run [flags] [--] <text>".into());
    }
    let json = given.json();
    let mut body = json!({ "text": text, "typed": true, "speak": "none" });
    for (flag, value) in given.flags.into_iter().filter(|(flag, _)| *flag != "json") {
        body[flag.replace('-', "_")] = match flag {
            _ if RUN_SWITCHES.contains(&flag) => json!(value == "true"),
            "artifact" => match value.rsplit_once(':') {
                Some((slug, version)) => json!({ "slug": slug, "version": parsed::<u32>(flag, version)? }),
                None => json!({ "slug": value }),
            },
            "max-turns" => json!(parsed::<u32>(flag, &value)?),
            "tools" => value.split(',').map(str::trim).filter(|tool| !tool.is_empty()).collect(),
            "mcp-servers" => json_or_file("--mcp-servers", &value)?,
            _ => json!(value),
        };
    }
    Ok(Run { body, json })
}

fn conversations(args: &[String]) -> Result<Request, String> {
    let read = |texts: &[&'static str], switches: &[&'static str]| Given::read(&args[1..], texts, switches);
    let one = |given: &Given| given.words("conversations", [(); 1]).map(|[id]| id.to_string());
    let path = |given: &Given| {
        let path = given.need("path")?;
        if path.is_empty() { return Ok(Vec::new()) }
        path.split(',').map(|at| parsed::<usize>("path", at.trim())).collect::<Result<Vec<_>, _>>()
    };
    Ok(match args.first().map(String::as_str) {
        Some("list") => {
            read(&[], &[])?.words("conversations", [])?;
            Request::new("GET", at(&["conversations"]))
        }
        Some("get") => Request::new("GET", at(&["conversations", &one(&read(&[], &[])?)?])),
        Some("delete") => Request::new("DELETE", at(&["conversations", &one(&read(&[], &[])?)?])),
        Some(what @ ("stop" | "compact")) => Request::new("POST", at(&["conversations", &one(&read(&[], &[])?)?, what])),
        Some("branch") => {
            let given = read(&["before"], &[])?;
            let before = given.get("before").map(|before| parsed::<i64>("before", before)).transpose()?;
            Request::new("POST", at(&["conversations", &one(&given)?, "branch"])).with(before.map_or(json!({}), |before| json!({ "before": before })))
        }
        Some("picks") => {
            let given = read(&PICKS, &[])?;
            let (path, picks) = (at(&["conversations", &one(&given)?, "picks"]), given.texts(&PICKS));
            if picks.is_empty() { Request::new("GET", path) } else { Request::new("PATCH", path).with(picks.into()) }
        }
        Some("exchanges") => {
            const CURSOR: [&str; 5] = ["before", "after", "from", "to", "limit"];
            let given = read(&CURSOR, &[])?;
            Request::new("GET", at(&["conversations", &one(&given)?, "exchanges"]) + &given.query(&CURSOR))
        }
        Some("check") => {
            let given = read(&["path"], &["done"])?;
            let [id, exchange] = given.words("conversations", [(); 2])?;
            let body = json!({ "path": path(&given)?, "done": given.need("done")? == "true" });
            Request::new("POST", at(&["conversations", id, "exchanges", exchange, "check"])).with(body)
        }
        Some("choose") => {
            let given = read(&["path"], &[])?;
            let [id, exchange, chosen @ ..] = &given.words[..] else { return Err(usage("conversations")) };
            if chosen.is_empty() {
                return Err("Say what to choose, after the exchange".into());
            }
            Request::new("POST", at(&["conversations", id, "exchanges", exchange, "choose"])).with(json!({ "path": path(&given)?, "chosen": chosen }))
        }
        Some("refill") => {
            let given = read(&["path"], &[])?;
            let [id, exchange, slot] = given.words("conversations", [(); 3])?;
            let body = json!({ "path": path(&given)?, "slot": json_or_file("The slot", slot)? });
            Request::new("POST", at(&["conversations", id, "exchanges", exchange, "refill"])).with(body)
        }
        _ => return Err(usage("conversations")),
    })
}

fn watches(args: &[String], from: &Caller) -> Result<Request, String> {
    if args.first().is_none_or(|word| word != "start") {
        let given = Given::read(args, &[], &[])?;
        return match given.words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["list"] => Ok(Request::new("GET", at(&["watches"]))),
            ["delete", id] => Ok(Request::new("DELETE", at(&["watches", id]))),
            _ => Err(usage("watches")),
        };
    }
    let given = Given::leading(&args[1..], &["conversation", "cwd"], &[])?;
    let conversation = given.get("conversation").or(from.conversation.as_deref()).filter(|conversation| !conversation.is_empty())
        .ok_or("Run it in a conversation, or give one with --conversation: its output comes back there.")?;
    if given.words.is_empty() {
        return Err("Say what to watch: saambha watches start [--conversation <id>] [--cwd <dir>] <command>".into());
    }
    let cwd = given.get("cwd").map_or_else(|| from.cwd.clone(), |dir| from.cwd.join(dir));
    let request = Request::new("POST", at(&["watches"])).with(json!({ "command": given.words.join(" "), "conversation": conversation, "cwd": cwd }));
    Ok(given.shown(request, |reply| format!("Watching in the background (id {}): its exit status and output will come back to the conversation.", reply["id"])))
}

fn tasks(args: &[String], from: &Caller) -> Result<Request, String> {
    let (texts, switches): (&[&str], &[&str]) = match args.first().map(String::as_str) {
        Some("add" | "set") => (&["schedule", "description", "prompt", "exec", "agent", "cwd"], &["on", "catch-up"]),
        _ => (&[], &[]),
    };
    let given = Given::read(args, texts, switches)?;
    let mut body = Map::new();
    for (flag, value) in given.flags.iter().filter(|(flag, _)| *flag != "json") {
        body.insert(flag.replace('-', "_"), match *flag {
            "agent" => or_none(value, |agent| Ok(json!(agent)))?,
            "cwd" => or_none(value, |dir| Ok(json!(from.cwd.join(dir))))?,
            _ if switches.contains(flag) => json!(value == "true"),
            _ => json!(value),
        });
    }
    Ok(match given.words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["list"] => Request::new("GET", at(&["tasks"])),
        ["get", name] => Request::new("GET", at(&["tasks", name])),
        ["add", name] => {
            given.need("schedule")?;
            if given.get("prompt").is_some() == given.get("exec").is_some() {
                return Err("Give what it runs, with either --prompt or --exec".into());
            }
            body.insert("name".into(), json!(name));
            Request::new("POST", at(&["tasks"])).with(body.into())
        }
        ["set", _] if body.is_empty() => return Err(format!("Say what to set.\n{}", usage("tasks"))),
        ["set", name] => Request::new("PATCH", at(&["tasks", name])).with(body.into()),
        ["delete", name] => Request::new("DELETE", at(&["tasks", name])),
        ["run", name] => Request::new("POST", at(&["tasks", name, "run"])),
        _ => return Err(usage("tasks")),
    })
}

fn artifacts(args: &[String]) -> Result<Request, String> {
    let texts: &[&str] = match args.first().map(String::as_str) {
        Some("get" | "delete") => &["version"],
        Some("set") => &["title", "subtitle", "data"],
        _ => &[],
    };
    let given = Given::read(args, texts, &[])?;
    let version = given.get("version").map(|version| parsed::<u32>("version", version)).transpose()?;
    Ok(match given.words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["list"] => Request::new("GET", at(&["artifacts"])),
        ["get", slug] => Request::new("GET", match version {
            Some(version) => at(&["artifacts", slug, "versions", &version.to_string()]),
            None => at(&["artifacts", slug]),
        }),
        ["set", slug] => set_artifact(&given, slug, None)?,
        ["set", slug, file] => set_artifact(&given, slug, Some(file))?,
        ["refresh", slug] => Request::new("POST", at(&["artifacts", slug, "refresh"])),
        ["delete", slug] => Request::new("DELETE", at(&["artifacts", slug]) + &given.query(&["version"])),
        ["restore", slug, version] => Request::new("POST", at(&["artifacts", slug, "versions", version, "restore"])),
        ["chats", slug] => Request::new("GET", at(&["artifacts", slug, "chats"])),
        ["chats", slug, "new"] => Request::new("POST", at(&["artifacts", slug, "chats"])).with(json!({})),
        ["chats", slug, "attach", id] => Request::new("POST", at(&["artifacts", slug, "chats"])).with(json!({ "conversation": id })),
        ["chats", slug, "select", id] => Request::new("PUT", at(&["artifacts", slug, "chats", "selected"])).with(json!({ "conversation": id })),
        _ => return Err(usage("artifacts")),
    })
}

/// Saves the body in [file], or on the input, as the artifact [slug].
fn set_artifact(given: &Given, slug: &str, file: Option<&str>) -> Result<Request, String> {
    let title = given.get("title").ok_or("Say what its title is, with --title")?;
    let read = |what: &str, file: Option<&str>| -> Result<Value, String> {
        let text = file.map_or_else(|| std::io::read_to_string(std::io::stdin()), std::fs::read_to_string);
        text.map_err(|e| e.to_string()).and_then(|text| serde_json::from_str(&text).map_err(|e| format!("it isn't JSON: {e}")))
            .map_err(|why| format!("Can't read the artifact's {what} from {}: {why}", file.unwrap_or("the input")))
    };
    let data = given.get("data").map_or_else(|| Ok(json!({})), |file| read("data", Some(file)))?;
    let body = json!({ "title": title, "subtitle": given.get("subtitle").unwrap_or_default(), "body": read("body", file)?, "data": data });
    Ok(Request::new("PUT", at(&["artifacts", slug])).with(body))
}

/// What [value] is, or null for "none".
fn or_none(value: &str, read: impl FnOnce(&str) -> Result<Value, String>) -> Result<Value, String> {
    if value == "none" { Ok(Value::Null) } else { read(value) }
}

fn harnesses(args: &[String]) -> Result<Request, String> {
    let (texts, switches): (&[&str], &[&str]) = match args.first().map(String::as_str) {
        Some("list") => (&[], &["probe"]),
        Some("models") => (&[], &["all"]),
        Some("set-model") => (&["effort", "auto-compact"], &["hidden"]),
        _ => (&[], &[]),
    };
    let given = Given::read(args, texts, switches)?;
    Ok(match given.words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["list"] => Request::new("GET", at(&["harnesses"]) + &given.query(&["probe"])),
        ["models", name] => Request::new("GET", at(&["harnesses", name, "models"]) + &given.query(&["all"])),
        ["set-model", name, model] => {
            let mut body = Map::new();
            if let Some(effort) = given.get("effort") {
                body.insert("effort".into(), or_none(effort, |effort| Ok(json!(effort)))?);
            }
            if let Some(share) = given.get("auto-compact") {
                body.insert("auto_compact".into(), or_none(share, |share| Ok(json!(parsed::<f64>("auto-compact", share)?)))?);
            }
            if let Some(hidden) = given.get("hidden") {
                body.insert("hidden".into(), json!(hidden == "true"));
            }
            Request::new("PATCH", at(&["harnesses", name, "models", model])).with(body.into())
        }
        _ => return Err(usage("harnesses")),
    })
}

fn preferences(args: &[String], from: &Caller) -> Result<Request, String> {
    let setting = args.first().is_some_and(|word| word == "set");
    let texts: &[&str] = &["auto-compact", "role-new-chats", "role-titles", "role-tasks", "microphone", "speaker", "voice-model", "skills-dir", "agent-timeout"];
    let given = if setting { Given::read(args, texts, &["voice-disabled"])? } else { Given::read(args, &[], &[])? };
    let path = at(&["preferences"]);
    match given.words("preferences", [(); 1])? {
        ["get"] => return Ok(Request::new("GET", path)),
        ["set"] => {}
        _ => return Err(usage("preferences")),
    }
    let mut body = json!({});
    for (flag, value) in given.flags.iter().filter(|(flag, _)| *flag != "json") {
        let pair = |value: &str| {
            let (harness, model) = value.split_once(':').ok_or_else(|| format!("--{flag} is a harness and its model, as <harness>:<model>, not {value:?}"))?;
            Ok(json!({ "harness": harness, "model": model }))
        };
        match *flag {
            "auto-compact" => body["auto_compact"] = json!(parsed::<f64>(flag, value)?),
            "role-new-chats" => body["roles"]["new_chats"] = pair(value)?,
            "role-titles" => body["roles"]["titles"] = or_none(value, pair)?,
            "role-tasks" => body["roles"]["tasks"] = or_none(value, pair)?,
            "voice-disabled" => body["voice"]["disabled"] = json!(value == "true"),
            "voice-model" => body["voice"]["model"] = or_none(value, |path| Ok(json!(from.cwd.join(path))))?,
            "microphone" | "speaker" => body["voice"][*flag] = json!(value),
            "skills-dir" => body["advanced"]["skills_dir"] = json!(value),
            "agent-timeout" => body["advanced"]["agent_timeout"] = json!(parsed::<u64>(flag, value)?),
            other => unreachable!("--{other} is one of the flags"),
        }
    }
    if body == json!({}) {
        return Err(format!("Say what to set.\n{}", usage("preferences")));
    }
    Ok(Request::new("PATCH", path).with(body))
}

/// Its flags are the settings to restart with, all of which take a value.
fn restart(args: &[String]) -> Result<Request, String> {
    let (mut settings, mut json, mut args) = (Vec::new(), false, args.iter());
    while let Some(arg) = args.next() {
        if arg == "--json" {
            json = true;
            continue;
        }
        settings.push(arg.clone());
        if arg.starts_with("--") && !arg.contains('=') {
            settings.extend(args.next().cloned());
        }
    }
    let read = crate::settings::from_args(&settings)?;
    if let Some(stray) = read.rest.first() {
        return Err(format!("restart takes only --setting-name value flags, not {stray:?}"));
    }
    if read.connect.is_some() {
        return Err("restart starts a server again, so it can't --connect to another".into());
    }
    crate::settings::check(&read.overrides)?;
    let request = Request::new("POST", at(&["restart"])).with(json!({ "args": settings }));
    Ok(if json { request } else { request.showing(|_| "Saambha restarts once it's idle.".into()) })
}

pub fn raw(reply: &Value) -> String {
    format!("{reply:#}")
}

fn text_of(reply: &Value) -> &str {
    reply["text"].as_str().unwrap_or_default()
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

const UNREACHABLE: &str = "Couldn't reach Saambha: is it running?";

/// The running Saambha's API.
pub struct Client {
    pub ca: PathBuf,
    pub port: u16,
}

impl Client {
    /// Without a time limit, as giving up on a command stops its run.
    pub fn send(&self, request: &Request) -> Result<Value, String> {
        let (curl, input) = self.asking(request);
        answer(curl, &input)
    }

    /// Sends [request], one that streams, and tells [on_event] of each event's data till the stream is over, or
    /// till it breaks.
    pub fn stream(&self, request: &Request, mut on_event: impl FnMut(&Value) -> ControlFlow<()>) -> Result<(), String> {
        let (mut curl, input) = self.asking(request);
        // SAFETY: prctl is a plain syscall, fine between fork and exec.
        unsafe {
            // It goes with us however we end, so what's streamed stops too.
            curl.arg("--no-buffer").pre_exec(|| match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            });
        }
        let mut curl = curl.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|_| UNREACHABLE)?;
        let _ = curl.stdin.take().expect("piped").write_all(input.as_bytes());
        let answer = events(BufReader::new(curl.stdout.take().expect("piped")), &mut on_event);
        let Some(answer) = answer else {
            let _ = curl.kill();
            let _ = curl.wait();
            return Ok(());
        };
        let accepted = answer.lines().last().is_some_and(|status| status.starts_with('2'));
        match (curl.wait().is_ok_and(|ended| ended.success()), accepted) {
            (true, true) => Ok(()),
            (true, false) => read(&answer).map(|_| ()),
            (false, true) => Err("Saambha's stream was cut off".into()),
            (false, false) => Err(UNREACHABLE.into()),
        }
    }

    /// The curl that sends [request], and what to give it on its input.
    fn asking(&self, request: &Request) -> (Command, String) {
        let mut curl = self.curl(request.method, &request.path);
        if request.body.is_some() {
            // On its input, as one argument can't be as long as a body.
            curl.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
        }
        (curl, request.body.as_ref().map(Value::to_string).unwrap_or_default())
    }

    /// Sends the recording [audio] to run what's said in it.
    pub fn send_voice(&self, audio: &Path) -> Result<Value, String> {
        let mut curl = self.curl("POST", "voice");
        curl.args(["--max-time", "130", "-F", &format!("audio=@{};type=audio/wav", audio.display())]);
        answer(curl, "")
    }

    fn curl(&self, method: &str, path: &str) -> Command {
        let mut curl = Command::new("curl");
        curl.args(["-sS", "--globoff", "--path-as-is", "--connect-timeout", "10", "-w", "\n%{http_code}", "-X", method, "--cacert"]).arg(&self.ca)
            .arg(format!("https://127.0.0.1:{}/{path}", self.port));
        curl
    }
}

/// What [curl], given [input], is answered, its status after it on a line of its own, or why it was refused.
fn answer(mut curl: Command, input: &str) -> Result<Value, String> {
    let out = curl.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().and_then(|mut curl| {
        // A curl that can't connect may not read it: its exit status says so.
        let _ = curl.stdin.take().expect("piped").write_all(input.as_bytes());
        curl.wait_with_output()
    });
    let out = out.ok().filter(|out| out.status.success()).ok_or(UNREACHABLE)?;
    read(&String::from_utf8_lossy(&out.stdout))
}

/// Tells [on_event] of the data of each event curl prints to [output], and returns the rest: curl's own last line, the
/// status, after a refusal's body. None if it's told to stop.
fn events(output: impl BufRead, on_event: &mut impl FnMut(&Value) -> ControlFlow<()>) -> Option<String> {
    let mut rest = Vec::new();
    for line in output.lines().map_while(Result::ok) {
        if let Some(data) = line.strip_prefix("data:") {
            if serde_json::from_str(data).is_ok_and(|data| on_event(&data).is_break()) {
                return None;
            }
        } else if !line.is_empty() && !line.starts_with(':') && !line.starts_with("event:") {
            rest.push(line);
        }
    }
    Some(rest.join("\n"))
}

fn read(answer: &str) -> Result<Value, String> {
    let (reply, status) = answer.rsplit_once('\n').unwrap_or_default();
    let reply = serde_json::from_str::<Value>(reply).map_err(|_| format!("Saambha's answer isn't JSON (HTTP {status})"))?;
    if status.starts_with('2') {
        return Ok(reply);
    }
    Err(reply["detail"].as_str().map_or_else(|| format!("Saambha refused it (HTTP {status})"), String::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    fn asked(args: &[&str]) -> Result<Request, String> {
        request(&words(args), &Caller { conversation: Some("c1".into()), cwd: "/work".into() })
    }

    fn made(args: &[&str]) -> (&'static str, String, Value) {
        let Request { method, path, body, .. } = asked(args).unwrap_or_else(|why| panic!("{args:?}: {why}"));
        (method, path, body.unwrap_or_default())
    }

    fn body_of(flags: &[&str]) -> Value {
        made(&[&["commands", "run"], flags].concat()).2
    }

    // CMD-9
    #[test]
    fn a_command_is_typed_and_unspoken_unless_told_otherwise() {
        assert_eq!(made(&["commands", "run", "play", "music"]), ("POST", "commands".into(), json!({"text": "play music", "typed": true, "speak": "none"})));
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
            (&["--artifact", "board"], json!({"artifact": {"slug": "board"}})),
            (&["--artifact=board:3", "--typed"], json!({"artifact": {"slug": "board", "version": 3}, "typed": true})),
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

    // CMD-9, ART-2, WATCH-1, SRV-3
    #[test]
    fn each_endpoint_has_its_command() {
        for (args, method, path, body) in [
            (&["commands", "get", "run-1"][..], "GET", "commands/run-1", Value::Null),
            (&["commands", "delete", "no such/run"], "DELETE", "commands/no%20such%2Frun", Value::Null),
            (&["status"], "GET", "status", Value::Null),
            (&["settings", "--json"], "GET", "settings", Value::Null),
            (&["open", "c2"], "PUT", "open", json!({"conversation": "c2"})),
            (&["close"], "DELETE", "open", Value::Null),
            (&["stop"], "POST", "stop", Value::Null),
            (&["restart", "--port", "9000", "--json", "--prompt", "--json"], "POST", "restart", json!({"args": ["--port", "9000", "--prompt", "--json"]})),
            (&["waiting", "steer", "3"], "POST", "waiting/3/steer", Value::Null),
            (&["waiting", "delete", "3"], "DELETE", "waiting/3", Value::Null),
            (&["speech", "pause"], "PATCH", "speech", json!({"paused": true})),
            (&["speech", "resume"], "PATCH", "speech", json!({"paused": false})),
            (&["speech", "stop"], "DELETE", "speech", Value::Null),
            (&["conversations", "list"], "GET", "conversations", Value::Null),
            (&["conversations", "get", "c", "--json"], "GET", "conversations/c", Value::Null),
            (&["conversations", "delete", "c"], "DELETE", "conversations/c", Value::Null),
            (&["conversations", "stop", "c"], "POST", "conversations/c/stop", Value::Null),
            (&["conversations", "branch", "c"], "POST", "conversations/c/branch", json!({})),
            (&["conversations", "branch", "c", "--before", "7"], "POST", "conversations/c/branch", json!({"before": 7})),
            (&["conversations", "compact", "c"], "POST", "conversations/c/compact", Value::Null),
            (&["conversations", "picks", "c"], "GET", "conversations/c/picks", Value::Null),
            (&["conversations", "picks", "c", "--model=opus"], "PATCH", "conversations/c/picks", json!({"model": "opus"})),
            (&["conversations", "exchanges", "c"], "GET", "conversations/c/exchanges", Value::Null),
            (&["conversations", "exchanges", "c", "--limit", "5", "--from", "2", "--to", "9"], "GET", "conversations/c/exchanges?from=2&to=9&limit=5", Value::Null),
            (&["conversations", "check", "c", "7", "--path", "0, 2", "--done", "false"], "POST", "conversations/c/exchanges/7/check", json!({"path": [0, 2], "done": false})),
            (&["conversations", "choose", "c", "7", "--path", "", "Red", "--", "--blue"], "POST", "conversations/c/exchanges/7/choose", json!({"path": [], "chosen": ["Red", "--blue"]})),
            (&["conversations", "refill", "c", "7", "--path", "0,1", r#"{"path": "/a"}"#], "POST", "conversations/c/exchanges/7/refill", json!({"path": [0, 1], "slot": {"path": "/a"}})),
            (&["picks"], "GET", "status", Value::Null),
            (&["picks", "--harness", "agy", "--effort", "low"], "PATCH", "picks", json!({"harness": "agy", "effort": "low"})),
            (&["watches", "list"], "GET", "watches", Value::Null),
            (&["watches", "delete", "3"], "DELETE", "watches/3", Value::Null),
            (&["tasks", "list"], "GET", "tasks", Value::Null),
            (&["tasks", "get", "jobs"], "GET", "tasks/jobs", Value::Null),
            (&["tasks", "set", "jobs", "--on", "false"], "PATCH", "tasks/jobs", json!({"on": false})),
            (&["tasks", "set", "jobs", "--exec", "ls", "--cwd", "sub", "--agent", "none", "--schedule", "@daily", "--catch-up=false"], "PATCH", "tasks/jobs",
             json!({"exec": "ls", "cwd": "/work/sub", "agent": null, "schedule": "@daily", "catch_up": false})),
            (&["tasks", "set", "jobs", "--cwd", "none"], "PATCH", "tasks/jobs", json!({"cwd": null})),
            (&["tasks", "add", "jobs", "--schedule", "0 9 * * *", "--prompt", "Look", "--agent", "scout", "--description", "Jobs", "--on", "false"], "POST", "tasks",
             json!({"name": "jobs", "schedule": "0 9 * * *", "prompt": "Look", "agent": "scout", "description": "Jobs", "on": false})),
            (&["tasks", "add", "jobs", "--schedule=@hourly", "--exec", "ls", "--cwd", "/tmp", "--json"], "POST", "tasks",
             json!({"name": "jobs", "schedule": "@hourly", "exec": "ls", "cwd": "/tmp"})),
            (&["tasks", "delete", "jobs"], "DELETE", "tasks/jobs", Value::Null),
            (&["tasks", "run", "jobs"], "POST", "tasks/jobs/run", Value::Null),
            (&["agents"], "GET", "agents", Value::Null),
            (&["artifacts", "list"], "GET", "artifacts", Value::Null),
            (&["artifacts", "get", "a"], "GET", "artifacts/a", Value::Null),
            (&["artifacts", "get", "a", "--version", "2"], "GET", "artifacts/a/versions/2", Value::Null),
            (&["artifacts", "refresh", "a"], "POST", "artifacts/a/refresh", Value::Null),
            (&["artifacts", "delete", "a"], "DELETE", "artifacts/a", Value::Null),
            (&["artifacts", "delete", "a", "--version=2"], "DELETE", "artifacts/a?version=2", Value::Null),
            (&["artifacts", "restore", "a", "2"], "POST", "artifacts/a/versions/2/restore", Value::Null),
            (&["artifacts", "chats", "a"], "GET", "artifacts/a/chats", Value::Null),
            (&["artifacts", "chats", "a", "new"], "POST", "artifacts/a/chats", json!({})),
            (&["artifacts", "chats", "a", "attach", "c"], "POST", "artifacts/a/chats", json!({"conversation": "c"})),
            (&["artifacts", "chats", "a", "select", "c"], "PUT", "artifacts/a/chats/selected", json!({"conversation": "c"})),
            (&["harnesses", "list"], "GET", "harnesses", Value::Null),
            (&["harnesses", "list", "--probe"], "GET", "harnesses?probe=true", Value::Null),
            (&["harnesses", "models", "claude", "--all"], "GET", "harnesses/claude/models?all=true", Value::Null),
            (&["harnesses", "set-model", "builtin", "gemma4:e4b", "--effort", "none", "--auto-compact", "0.5", "--hidden", "true"],
             "PATCH", "harnesses/builtin/models/gemma4%3Ae4b", json!({"effort": null, "auto_compact": 0.5, "hidden": true})),
            (&["preferences", "get"], "GET", "preferences", Value::Null),
            (&["preferences", "set", "--auto-compact", "0.6", "--role-new-chats", "builtin:gemma4:e4b", "--role-titles", "none", "--agent-timeout=60"], "PATCH", "preferences",
             json!({"auto_compact": 0.6, "roles": {"new_chats": {"harness": "builtin", "model": "gemma4:e4b"}, "titles": null}, "advanced": {"agent_timeout": 60}})),
            (&["preferences", "set", "--voice-disabled", "--microphone", "Mic", "--voice-model", "a.onnx", "--skills-dir", "~/a:/b"], "PATCH", "preferences",
             json!({"voice": {"disabled": true, "microphone": "Mic", "model": "/work/a.onnx"}, "advanced": {"skills_dir": "~/a:/b"}})),
            (&["actions", "run", "jobs.mark"], "POST", "actions/jobs.mark", json!({})),
            (&["providers", "list"], "GET", "providers", Value::Null),
            (&["providers", "run", "jobs.list", r#"{"state": "open"}"#], "POST", "providers/jobs.list", json!({"state": "open"})),
            (&["refs", "get", "out/a b.json"], "GET", "refs?path=%2Fwork%2Fout%2Fa%20b.json", Value::Null),
            (&["refs", "stream", "/a.json"], "GET", "refs/stream?path=%2Fa.json", Value::Null),
            (&["providers", "stream", "jobs.list"], "POST", "providers/jobs.list/stream", json!({})),
            (&["providers", "stream", "jobs.list", "[1]", "--json"], "POST", "providers/jobs.list/stream", json!([1])),
            (&["events"], "GET", "events", Value::Null),
            (&["logs", "get"], "GET", "logs", Value::Null),
            (&["logs", "get", "--offset", "12"], "GET", "logs?offset=12", Value::Null),
            (&["logs", "stream", "--offset=12"], "GET", "logs/stream?offset=12", Value::Null),
        ] {
            assert_eq!(made(args), (method, path.to_string(), body), "{args:?}");
        }
    }

    // ART-2
    #[test]
    fn an_artifacts_body_and_data_come_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            std::fs::write(dir.path().join(name), text).unwrap();
            dir.path().join(name).to_string_lossy().into_owned()
        };
        let (body, data) = (file("body.json", r#"{"type": "text", "text": "x"}"#), file("data.json", r#"{"n": {"value": 1}}"#));

        assert_eq!(made(&["artifacts", "set", "--title=T", "a", &body]), ("PUT", "artifacts/a".into(), json!({"title": "T", "subtitle": "", "body": {"type": "text", "text": "x"}, "data": {}})));
        assert_eq!(made(&["artifacts", "set", "a", "--title", "T", "--subtitle", "S", "--data", &data, &body]).2,
                   json!({"title": "T", "subtitle": "S", "body": {"type": "text", "text": "x"}, "data": {"n": {"value": 1}}}));
    }

    // WATCH-1
    #[test]
    fn a_watch_is_for_the_conversation_and_folder_its_run_in_unless_told_others() {
        assert_eq!(made(&["watches", "start", "gh", "pr", "checks", "--watch"]).2, json!({"command": "gh pr checks --watch", "conversation": "c1", "cwd": "/work"}));
        assert_eq!(made(&["watches", "start", "--conversation", "c2", "--cwd=sub", "true"]).2, json!({"command": "true", "conversation": "c2", "cwd": "/work/sub"}));
        let outside = Caller { conversation: None, cwd: "/work".into() };
        assert!(request(&words(&["watches", "start", "true"]), &outside).is_err());
        assert!(request(&words(&["watches", "start", "--conversation=c2", "true"]), &outside).is_ok());
    }

    // CMD-9
    #[test]
    fn wrong_arguments_say_what_is_wrong() {
        for (args, why) in [
            (&[][..], "Usage"),
            (&["commands", "run"], "Say what to run"), (&["commands", "run", "--raw"], "Say what to run"), (&["commands", "run", "--raw", "true"], "Say what to run"),
            (&["commands", "run", "--colour", "red", "Paint"], "no flag --colour"), (&["commands", "run", "--id", "x", "hi"], "no flag --id"),
            (&["commands", "run", "--agent"], "--agent needs a value"), (&["commands", "run", "--artifact", "a:x", "hi"], "--artifact"),
            (&["commands", "run", "--async=maybe", "hi"], "--async is true or false"), (&["commands", "run", "--max-turns", "few", "hi"], "--max-turns"),
            (&["commands", "run", "--mcp-servers", "{", "hi"], "--mcp-servers isn't JSON"), (&["commands", "run", "--mcp-servers", "@/no/such", "hi"], "/no/such"),
            (&["commands", "get"], "Usage: saambha commands run"), (&["commands"], "Usage"), (&["status", "--port"], "no flag --port"), (&["stop", "run-1"], "Usage"),
            (&["stop", "--id", "run-1"], "no flag --id"), (&["open"], "Usage: saambha open"), (&["waiting", "steer"], "Usage"), (&["speech"], "Usage"),
            (&["watches", "start"], "Say what to watch"), (&["watches", "start", "--id", "3", "true"], "no flag --id"), (&["watches"], "Usage"),
            (&["restart", "now"], "\"now\""), (&["restart", "--port"], "--port needs a value"), (&["restart", "--colour", "red"], "no setting --colour"), (&["restart", "--connect", "https://a"], "--connect"),
            (&["conversations"], "Usage"), (&["conversations", "get"], "Usage"), (&["conversations", "rename", "c"], "Usage"), (&["conversations", "list", "c"], "Usage"),
            (&["conversations", "branch", "c", "--before", "x"], "--before"), (&["conversations", "check", "c", "1", "--done"], "Give --path"),
            (&["conversations", "check", "c", "1", "--path", "0"], "Give --done"), (&["conversations", "check", "c", "1", "--path", "a", "--done"], "--path"),
            (&["conversations", "choose", "c", "1", "--path", "0"], "Say what to choose"),
            (&["conversations", "refill", "c", "1", "--path", "0"], "Usage"), (&["conversations", "refill", "c", "1", "--path", "0", "{"], "The slot isn't JSON"),
            (&["conversations", "refill", "c", "1", "{}"], "Give --path"),
            (&["tasks", "set", "jobs"], "Say what to set"), (&["tasks", "add", "jobs", "--prompt", "x"], "Give --schedule"), (&["tasks", "add", "--schedule", "@daily", "--prompt", "x"], "Usage: saambha tasks"),
            (&["tasks", "add", "jobs", "--schedule", "@daily"], "--prompt or --exec"), (&["tasks", "add", "jobs", "--schedule", "@daily", "--prompt", "x", "--exec", "y"], "--prompt or --exec"), (&["tasks", "run", "jobs", "--on"], "no flag --on"),
            (&["artifacts", "set", "a"], "--title"), (&["artifacts", "set", "a", "--title"], "--title needs a value"), (&["artifacts", "list", "a"], "Usage"),
            (&["artifacts", "list", "--title", "T"], "no flag --title"), (&["artifacts", "get", "a", "--version", "x"], "--version"),
            (&["artifacts", "restore", "a"], "Usage"), (&["artifacts", "chats", "a", "select"], "Usage"), (&["artifacts", "rename", "a"], "Usage"),
            (&["harnesses", "set-model", "claude"], "Usage"), (&["harnesses", "set-model", "claude", "opus", "--auto-compact", "half"], "--auto-compact"),
            (&["preferences", "set"], "Say what to set"), (&["preferences", "set", "--role-tasks", "claude"], "<harness>:<model>"),
            (&["preferences", "get", "--microphone", "x"], "no flag --microphone"),
            (&["actions", "run"], "Usage"), (&["actions", "run", "a.b", "{"], "isn't JSON"), (&["refs", "get"], "Usage"), (&["logs", "all"], "Usage: saambha logs"), (&["logs"], "Usage: saambha logs"),
            (&["events", "all"], "Usage: saambha events"), (&["providers", "stream"], "Usage: saambha providers"), (&["refs", "stream"], "Usage: saambha refs"),
            (&["ask", "hi"], "no command"), (&["command", "run", "hi"], "no command"), (&["watch", "true"], "no command"), (&["reset"], "no command"),
        ] {
            let wrong = asked(args).err().unwrap_or_else(|| panic!("{args:?} is taken"));
            assert!(wrong.contains(why), "{args:?}: {wrong}");
        }
    }

    // CMD-9
    #[test]
    fn whats_printed_of_a_command_is_its_reply_or_how_to_follow_it() {
        let shown = |args: &[&str], reply: Value| (asked(&[&["commands", "run"], args].concat()).unwrap().shown)(&reply);
        assert_eq!(shown(&["hi"], json!({"input": "hi", "text": "Hello.", "details": "More.", "ui": null, "next": ""})), "Hello.\n\nMore.");
        let agents = json!({"input": "hi", "text": "done", "conversation": "c", "branch": "agents/a/c", "files": ["a.rs", "b.rs"]});
        assert_eq!(shown(&["--agent=a", "hi"], agents.clone()), "done\n\nConversation: c\nBranch: agents/a/c\nFiles: a.rs, b.rs");
        assert_eq!(shown(&["--agent=a", "hi"], json!({"text": "done", "conversation": "c", "branch": null, "files": []})), "done\n\nConversation: c\nIt changed nothing.");
        assert_eq!(shown(&["--async", "hi"], json!({"id": "run-1", "conversation": "c"})), "Run: run-1\nConversation: c");
        assert_eq!(shown(&["--async", "hi"], json!({"id": "run-1"})), "Run: run-1");
        assert_eq!(serde_json::from_str::<Value>(&shown(&["--json", "hi"], agents.clone())).unwrap(), agents);
    }

    // CMD-9
    #[test]
    fn answers_are_printed_as_json_where_nothing_reads_better_or_when_asked() {
        let shown = |args: &[&str], reply: &Value| (asked(args).unwrap().shown)(reply);
        let json = |text: String| serde_json::from_str::<Value>(&text).unwrap();
        let logs = json!({"text": "one\ntwo\n", "offset": 8});
        assert_eq!((shown(&["logs", "get"], &logs), json(shown(&["logs", "get", "--json"], &logs))), ("one\ntwo".into(), logs));
        let agents = json!([{"name": "a", "description": "Codes"}]);
        assert_eq!((shown(&["agents"], &agents), json(shown(&["agents", "--json"], &agents))), ("a: Codes".into(), agents));
        let status = json!({"ok": true, "new_picks": {"harness": "agy"}});
        assert_eq!((json(shown(&["picks"], &status)), json(shown(&["status"], &status))), (json!({"harness": "agy"}), status));
        let started = json!({"ok": true, "id": 3});
        assert!(shown(&["watches", "start", "true"], &started).contains("id 3"));
        assert_eq!(json(shown(&["watches", "start", "--json", "true"], &started)), started);
        assert_eq!(json(shown(&["restart", "--json"], &json!({"ok": true}))), json!({"ok": true}));
    }

    // CMD-9
    #[test]
    fn an_answer_is_a_refusal_by_its_status_whatever_it_holds() {
        assert_eq!(read("{\"detail\": \"a value\"}\n200"), Ok(json!({"detail": "a value"})));
        assert_eq!(read("{\"detail\": \"No such run\"}\n404"), Err("No such run".into()));
        assert!(read("\n500").is_err_and(|why| why.contains("500")));
    }

    // CMD-9
    #[test]
    fn a_streams_events_are_printed_as_json_lines_but_the_logs_text() {
        let shown = |args: &[&str], data: &Value| {
            let request = asked(args).unwrap();
            assert!(request.streams, "{args:?}");
            (request.shown)(data)
        };
        let log = json!({"text": "one\ntw", "offset": 6});
        assert_eq!(shown(&["logs", "stream"], &log), "one\ntw");
        for args in [&["logs", "stream", "--json"][..], &["events"], &["events", "--json"], &["refs", "stream", "a"], &["providers", "stream", "a.b"]] {
            let line = shown(args, &log);
            assert!(line.ends_with('\n') && line.lines().count() == 1, "{line:?}");
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), log);
        }
    }

    // CMD-9
    #[test]
    fn a_streams_events_are_told_apart_from_its_refusal() {
        let read = |output: &str, most: usize| {
            let mut told = Vec::new();
            let rest = events(output.as_bytes(), &mut |data| {
                told.push(data.clone());
                if told.len() == most { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            });
            (told, rest)
        };
        let streamed = "event: data\ndata: {\"data\":1}\n\n:\n\nevent: error\ndata: {\"detail\":\"no\"}\n\n\n200";
        assert_eq!(read(streamed, 9), (vec![json!({"data": 1}), json!({"detail": "no"})], Some("200".into())));
        assert_eq!(read(streamed, 1), (vec![json!({"data": 1})], None));
        let (told, refused) = read("{\"detail\":\"No such\"}\n404", 9);
        assert_eq!((told, super::read(&refused.unwrap())), (vec![], Err("No such".into())));
    }
}
