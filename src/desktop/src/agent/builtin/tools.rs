//! What the model can do, as pi's tools do it: read, bash, edit and write, in the workspace. Output is
//! cut to MAX_LINES lines or MAX_BYTES, whichever comes first: pi's lines, but fewer bytes than its 50KB,
//! so a result takes at most about half a local model's context (16K tokens).

mod bash;
mod edit;

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

use crate::agent::sandbox::Sandbox;

const MAX_LINES: usize = 2000;
const MAX_BYTES: usize = 32 * 1024;

/// What bash may not run, and why: the rules agent/.agy/hooks.json and agent/.claude/settings.json give
/// the other harnesses.
pub fn blocked(command: &str) -> Option<&'static str> {
    let word_at = |at: usize, word: &str| {
        let before = command[..at].chars().next_back();
        let after = command[at + word.len()..].chars().next();
        before.is_none_or(|c| c.is_whitespace() || ";|&".contains(c)) && after.is_none_or(char::is_whitespace)
    };
    if command.match_indices("sudo").any(|(at, word)| word_at(at, word)) {
        return Some("sudo is not allowed");
    }
    let recursive_force = command.match_indices("rm").any(|(at, _)| {
        let rest = &command[at + 2..];
        let flags = rest.trim_start();
        let flags: String = flags.strip_prefix('-').filter(|_| flags.len() < rest.len()).unwrap_or_default()
            .chars().take_while(char::is_ascii_alphabetic).collect();
        flags.contains(['r', 'R']) && flags.contains('f')
    });
    recursive_force.then_some("rm -rf is not allowed")
}

/// The tools' definitions, for the model.
pub fn definitions() -> Vec<Value> {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| json!({"type": "function", "function": {
        "name": name, "description": description,
        "parameters": {"type": "object", "properties": properties, "required": required},
    }});
    let limits = format!("{MAX_LINES} lines or {}KB (whichever is hit first)", MAX_BYTES / 1024);
    vec![
        tool("read", &format!("Read a text file or an image file (PNG, JPEG, GIF, WebP). An image is shown to you. Text is truncated \
                               to {limits}. Use offset/limit for large text files."), json!({
            "path": {"type": "string", "description": "Path to the file to read (relative or absolute)"},
            "offset": {"type": "number", "description": "Line number to start reading from (1-indexed)"},
            "limit": {"type": "number", "description": "Maximum number of lines to read"},
        }), &["path"]),
        tool("bash", &format!("Execute a bash command in the current working directory. Returns stdout and stderr. Output is \
                               truncated to the last {limits}. If truncated, full output is saved to a temp file. Optionally provide a timeout in seconds."), json!({
            "command": {"type": "string", "description": "Shell command to execute"},
            "timeout": {"type": "number", "description": "Timeout in seconds (optional, no default timeout)"},
        }), &["command"]),
        tool("edit", "Edit a single file using exact text replacement. Every edits[].oldText must match a unique, non-overlapping \
                      region of the original file. If two changes affect the same block or nearby lines, merge them into one edit.", json!({
            "path": {"type": "string", "description": "Path to the file to edit (relative or absolute)"},
            "edits": {"type": "array", "description": "One or more targeted replacements, each matched against the original file", "items": {
                "type": "object", "required": ["oldText", "newText"], "properties": {
                    "oldText": {"type": "string", "description": "Exact text for one targeted replacement, unique in the original file"},
                    "newText": {"type": "string", "description": "Replacement text for this targeted edit"},
                },
            }},
        }), &["path", "edits"]),
        tool("write", "Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories.", json!({
            "path": {"type": "string", "description": "Path to the file to write (relative or absolute)"},
            "content": {"type": "string", "description": "Content to write to the file"},
        }), &["path", "content"]),
    ]
}

/// What a tool gave back: its text, and its images as OpenAI's image_url content parts.
#[derive(Debug, PartialEq)]
pub struct Output {
    pub text: String,
    pub images: Vec<Value>,
}

impl From<String> for Output {
    fn from(text: String) -> Output {
        Output { text, images: Vec::new() }
    }
}

/// The image [data] (in base64) of the type [mime], as OpenAI's image_url content part.
pub fn image_part(mime: &str, data: &str) -> Value {
    json!({"type": "image_url", "image_url": {"url": format!("data:{mime};base64,{data}")}})
}

/// The MIME type of the image file [bytes] are, by its header; None if they aren't one the model can be shown.
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

pub struct Tools {
    workspace: PathBuf,
    home: PathBuf,
    /// Where a command's output too long to give the model whole is saved, for it to read.
    output_dir: PathBuf,
    /// What the tools can reach: commands run in it, and files are read and changed only within it.
    sandbox: Option<Arc<Sandbox>>,
}

impl Tools {
    /// Relative paths are in [workspace], and ~ is [home].
    pub fn new(workspace: PathBuf, home: PathBuf, output_dir: PathBuf, sandbox: Option<Arc<Sandbox>>) -> Tools {
        Tools { workspace, home, output_dir, sandbox }
    }

    /// Runs the tool [name] with [args], for [conversation]: what it did, or why it couldn't, for the model.
    pub async fn run(&self, name: &str, args: &Value, conversation: &str) -> Output {
        let done = match name {
            "read" => self.read(args),
            "bash" => self.bash(args, conversation).await.map(Output::from),
            "edit" => self.writable(args).and_then(|path| edit::apply(&path, args["edits"].as_array())).map(Output::from),
            "write" => self.write(args).map(Output::from),
            _ => Err(format!("there's no tool {name:?}")),
        };
        done.unwrap_or_else(|why| format!("Error: {why}").into())
    }

    async fn bash(&self, args: &Value, conversation: &str) -> Result<String, String> {
        let command = text(args, "command")?;
        if let Some(why) = blocked(command) {
            return Err(why.into());
        }
        bash::run(command, args["timeout"].as_f64(), &self.workspace, conversation, &self.output_dir, self.sandbox.as_deref()).await
    }

    fn path(&self, args: &Value) -> Result<PathBuf, String> {
        let path = text(args, "path")?;
        Ok(match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None if path == "~" => self.home.clone(),
            None => self.workspace.join(path),
        })
    }

    /// The path in [args], if the sandbox (if any) lets it be read.
    fn readable(&self, args: &Value) -> Result<PathBuf, String> {
        let path = self.path(args)?;
        match &self.sandbox {
            Some(sandbox) if !sandbox.can_read(&path) => Err(format!("{} is outside what this agent can see", path.display())),
            _ => Ok(path),
        }
    }

    /// The path in [args], if the sandbox (if any) lets it be changed.
    fn writable(&self, args: &Value) -> Result<PathBuf, String> {
        let path = self.path(args)?;
        match &self.sandbox {
            Some(sandbox) if !sandbox.can_write(&path) => Err(format!("{} is outside what this agent can change", path.display())),
            _ => Ok(path),
        }
    }

    fn read(&self, args: &Value) -> Result<Output, String> {
        let path = self.readable(args)?;
        let bytes = std::fs::read(&path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
        if let Some(mime) = image_type(&bytes) {
            return Ok(Output { text: format!("Read image file ({mime})."), images: vec![image_part(mime, &BASE64_STANDARD.encode(&bytes))] });
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let start = args["offset"].as_u64().map_or(0, |offset| offset.saturating_sub(1) as usize);
        if start > 0 && start >= lines.len() {
            return Err(format!("offset {} is past the end of the file ({} lines)", start + 1, lines.len()));
        }
        let limit = args["limit"].as_u64().map_or(MAX_LINES, |limit| (limit as usize).min(MAX_LINES));
        let (mut shown, mut bytes) = (Vec::new(), 0);
        for line in lines.iter().skip(start).take(limit) {
            bytes += line.len() + 1;
            if bytes > MAX_BYTES && !shown.is_empty() {
                break;
            }
            shown.push(*line);
        }
        let end = start + shown.len();
        let mut out = shown.join("\n");
        if end < lines.len() {
            out.push_str(&format!("\n\n[Showing lines {}-{end} of {}. Use offset={} to continue.]", start + 1, lines.len(), end + 1));
        }
        Ok(out.into())
    }

    fn write(&self, args: &Value) -> Result<String, String> {
        let path = self.writable(args)?;
        let content = text(args, "content")?;
        path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, content))
            .map_err(|e| format!("can't write {}: {e}", path.display()))?;
        Ok(format!("Successfully wrote to {}", path.display()))
    }
}

fn text<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args[name].as_str().ok_or_else(|| format!("{name} is missing"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(dir: &tempfile::TempDir) -> Tools {
        std::fs::create_dir_all(dir.path().join("workspace")).unwrap();
        Tools::new(dir.path().join("workspace"), dir.path().join("home"), dir.path().to_path_buf(), None)
    }

    #[tokio::test]
    async fn in_a_sandbox_the_tools_reach_only_its_paths() {
        let w = crate::agent::sandbox::tests::world();
        let tools = Tools::new(w.path("rw"), w.path("home"), w.path("rw"), Some(Arc::new(w.sandbox.clone())));
        let path = |name: &str| w.path(name).to_string_lossy().into_owned();

        assert_eq!(tools.run("read", &json!({"path": path("ro/given")}), "c").await.text, "given");
        assert!(tools.run("read", &json!({"path": path("other/file")}), "c").await.text.starts_with("Error: "));
        std::fs::write(w.path("other/shot.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let hidden = tools.run("read", &json!({"path": path("other/shot.png")}), "c").await;
        assert!(hidden.text.starts_with("Error: ") && hidden.images.is_empty(), "{hidden:?}");
        assert!(tools.run("read", &json!({"path": "~/secret"}), "c").await.text.starts_with("Error: "));
        assert!(tools.run("write", &json!({"path": path("ro/new"), "content": "x"}), "c").await.text.starts_with("Error: "));
        assert!(tools.run("edit", &json!({"path": path("ro/given"), "edits": [{"oldText": "given", "newText": "taken"}]}), "c").await.text.starts_with("Error: "));
        assert!(tools.run("write", &json!({"path": "made.txt", "content": "made"}), "c").await.text.starts_with("Successfully"));
        assert_eq!(std::fs::read_to_string(w.path("rw/made.txt")).unwrap(), "made");
        let seen = tools.run("bash", &json!({"command": format!("cat {} {} 2>&1; echo done", path("other/file"), path("home/secret"))}), "c").await.text;
        assert_eq!(seen.matches("No such file").count(), 2, "{seen}");
    }

    #[test]
    fn sudo_and_rm_rf_are_blocked() {
        for command in ["sudo apt install x", "ls && sudo reboot", "echo|sudo tee f", "a;sudo b", "rm -rf /tmp/x", "rm -fr x", "rm  -Rf x", "cd / && rm -rf ~"] {
            assert!(blocked(command).is_some(), "{command}");
        }
        assert_eq!(blocked("sudo ls"), Some("sudo is not allowed"));
        assert_eq!(blocked("rm -rf x"), Some("rm -rf is not allowed"));
    }

    #[test]
    fn the_rest_runs() {
        for command in ["ls", "pseudo x", "sudoku", "rm -r x", "rm -f x", "rm x", "echo rm-rf"] {
            assert_eq!(blocked(command), None, "{command}");
        }
    }

    #[tokio::test]
    async fn bash_runs_in_the_workspace() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(tools(&dir).run("bash", &json!({"command": "pwd"}), "c").await.text, dir.path().join("workspace").display().to_string());
    }

    #[tokio::test]
    async fn bash_refuses_whats_blocked() {
        let dir = tempfile::tempdir().unwrap();
        let keep = dir.path().join("keep");
        std::fs::create_dir(&keep).unwrap();

        let out = tools(&dir).run("bash", &json!({"command": format!("rm -rf {}", keep.display())}), "c").await.text;

        assert_eq!(out, "Error: rm -rf is not allowed");
        assert!(keep.exists());
    }

    #[tokio::test]
    async fn read_gives_a_file_relative_to_the_workspace_or_home() {
        let dir = tempfile::tempdir().unwrap();
        let tools = tools(&dir);
        std::fs::write(dir.path().join("workspace/notes.txt"), "one\ntwo\n").unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        std::fs::write(dir.path().join("home/todo.txt"), "milk").unwrap();

        assert_eq!(tools.run("read", &json!({"path": "notes.txt"}), "c").await.text, "one\ntwo");
        assert_eq!(tools.run("read", &json!({"path": "~/todo.txt"}), "c").await.text, "milk");
        assert!(tools.run("read", &json!({"path": "/nowhere"}), "c").await.text.starts_with("Error: can't read /nowhere"));
    }

    #[tokio::test]
    async fn read_pages_through_a_long_file() {
        let dir = tempfile::tempdir().unwrap();
        let tools = tools(&dir);
        std::fs::write(dir.path().join("workspace/n.txt"), "1\n2\n3\n4\n5\n").unwrap();

        assert_eq!(tools.run("read", &json!({"path": "n.txt", "limit": 2}), "c").await.text, "1\n2\n\n[Showing lines 1-2 of 5. Use offset=3 to continue.]");
        assert_eq!(tools.run("read", &json!({"path": "n.txt", "offset": 4}), "c").await.text, "4\n5");
        assert_eq!(tools.run("read", &json!({"path": "n.txt", "offset": 9}), "c").await.text, "Error: offset 9 is past the end of the file (5 lines)");
    }

    // CHAT-43
    #[tokio::test]
    async fn read_tells_an_image_from_text_by_its_header_whatever_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let tools = tools(&dir);
        let image = |mime: &str, data: &str| Output {
            text: format!("Read image file ({mime})."),
            images: vec![json!({"type": "image_url", "image_url": {"url": format!("data:{mime};base64,{data}")}})],
        };
        let text = |text: &str| Output { text: text.into(), images: Vec::new() };
        for (name, bytes, expected) in [
            ("shot.txt", &b"\x89PNG\r\n\x1a\n"[..], image("image/png", "iVBORw0KGgo=")),
            ("shot.txt", b"\xff\xd8\xff\xe0", image("image/jpeg", "/9j/4A==")),
            ("shot.txt", b"GIF87a", image("image/gif", "R0lGODdh")),
            ("shot.txt", b"GIF89a", image("image/gif", "R0lGODlh")),
            ("shot.txt", b"RIFF\x04\0\0\0WEBP", image("image/webp", "UklGRgQAAABXRUJQ")),
            ("shot.png", b"not a png", text("not a png")),
            ("shot.png", b"RIFF1234WAVE", text("RIFF1234WAVE")),
            ("shot.png", b"GIF", text("GIF")),
        ] {
            std::fs::write(dir.path().join("workspace").join(name), bytes).unwrap();

            assert_eq!(tools.run("read", &json!({"path": name}), "c").await, expected);
        }
    }

    #[tokio::test]
    async fn edit_changes_the_file_at_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let tools = tools(&dir);
        std::fs::write(dir.path().join("workspace/f"), "Be kind.").unwrap();

        let out = tools.run("edit", &json!({"path": "f", "edits": [{"oldText": "kind", "newText": "nice"}]}), "c").await.text;

        assert_eq!(out, format!("Successfully replaced 1 block(s) in {}.", dir.path().join("workspace/f").display()));
        assert_eq!(std::fs::read_to_string(dir.path().join("workspace/f")).unwrap(), "Be nice.");
    }

    #[tokio::test]
    async fn write_makes_the_file_and_its_folders() {
        let dir = tempfile::tempdir().unwrap();

        let out = tools(&dir).run("write", &json!({"path": "skills/new/SKILL.md", "content": "hi"}), "c").await.text;

        let file = dir.path().join("workspace/skills/new/SKILL.md");
        assert_eq!(out, format!("Successfully wrote to {}", file.display()));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "hi");
    }

    #[tokio::test]
    async fn missing_arguments_and_unknown_tools_are_errors() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(tools(&dir).run("bash", &json!({}), "c").await.text, "Error: command is missing");
        assert_eq!(tools(&dir).run("edit", &json!({"path": "f"}), "c").await.text, "Error: no edits");
        assert_eq!(tools(&dir).run("browse", &json!({}), "c").await.text, "Error: there's no tool \"browse\"");
    }

    #[test]
    fn the_model_is_told_of_every_tool() {
        let names: Vec<Value> = definitions().iter().map(|tool| tool["function"]["name"].clone()).collect();

        assert_eq!(names, ["read", "bash", "edit", "write"]);
    }
}
