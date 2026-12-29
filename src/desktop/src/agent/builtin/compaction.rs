//! Keeping a long conversation within the model's context window, as pi does: once it nears the window,
//! the older messages are replaced by the model's summary of them (folded into the summary before, if
//! there is one), and the recent ones are kept as they are.

use serde_json::{Value, json};

/// How much of each tool result the summary is made from.
const TOOL_RESULT_CHARS: usize = 2000;

/// Roughly how many tokens a model takes an image as, however large its file: from a few hundred to
/// about 1,500, by the model.
const IMAGE_TOKENS: usize = 1000;

const SUMMARY_PREFIX: &str = "The conversation history before this point was compacted into the following summary:\n\n<summary>\n";
const SUMMARY_SUFFIX: &str = "\n</summary>";

const SYSTEM_PROMPT: &str = "You are a context summarization assistant. Your task is to read a conversation between a user and \
an AI assistant that controls their Linux desktop, then produce a structured summary following the exact format specified.

Do NOT continue the conversation. Do NOT respond to any questions in the conversation. ONLY output the structured summary.";

const FORMAT: &str = "Use this EXACT format:

## Requests
- [What the user asked for, in order, each marked (done) or (not done)]

## Facts and preferences
- [Everything the user said to remember or that they prefer: names, numbers, codes, choices]
- [Or \"(none)\"]

## Done on the computer
- [What was changed or run, with the commands, files, apps and settings involved]

## Open
- [What is unfinished or failed, and why]
- [Or \"(none)\"]

Keep each section concise. Preserve exact names, numbers, file paths, commands and error messages.";

/// Roughly how many tokens [message] takes: about four characters each, and IMAGE_TOKENS for each image.
pub fn tokens(message: &Value) -> usize {
    let images: Vec<&str> = images(message).collect();
    let text = message.to_string().len() - images.iter().map(|url| url.len()).sum::<usize>();
    text.div_ceil(4) + images.len() * IMAGE_TOKENS
}

/// The data URIs of the images in [message].
fn images(message: &Value) -> impl Iterator<Item = &str> {
    message["content"].as_array().into_iter().flatten().filter_map(|part| part["image_url"]["url"].as_str())
}

/// Roughly how many tokens a request of [messages] and [tools] takes.
pub fn used(messages: &[Value], tools: &[Value]) -> usize {
    messages.iter().map(tokens).sum::<usize>() + tokens(&json!(tools))
}

/// What to compact a conversation (without its system prompt) to.
#[derive(Debug, PartialEq)]
pub struct Plan {
    /// The summary already made of the messages before these.
    pub previous: Option<String>,
    pub summarize: Vec<Value>,
    pub keep: Vec<Value>,
}

/// Keeps the most recent [keep_tokens] or so of [messages], from a message of the user's or the
/// model's (never a tool's result or its images, which need the call before them); None if there's nothing older.
pub fn plan(messages: &[Value], keep_tokens: usize) -> Option<Plan> {
    let (previous, messages) = match messages.split_first() {
        Some((first, rest)) if summary_in(first).is_some() => (summary_in(first).map(String::from), rest),
        _ => (None, messages),
    };
    let can_cut = |at: usize| messages[at]["role"] != "tool" && !messages[at]["content"].is_array();
    let (mut kept, mut cut) = (0, 0);
    for at in (0..messages.len()).rev() {
        kept += tokens(&messages[at]);
        if kept >= keep_tokens {
            cut = (at..messages.len()).find(|&at| can_cut(at)).or_else(|| (0..at).rev().find(|&at| can_cut(at))).unwrap_or(0);
            break;
        }
    }
    (cut > 0).then(|| Plan { previous, summarize: messages[..cut].to_vec(), keep: messages[cut..].to_vec() })
}

/// The request for the summary of [plan]'s older messages.
pub fn request(plan: &Plan) -> Vec<Value> {
    let mut prompt = format!("<conversation>\n{}\n</conversation>\n\n", transcript(&plan.summarize));
    match &plan.previous {
        Some(previous) => prompt.push_str(&format!("<previous-summary>\n{previous}\n</previous-summary>\n\n\
            The messages above are NEW conversation messages to incorporate into the existing summary in <previous-summary>. \
            Keep everything in it that still matters, add what's new, and mark what has since been done.\n\n{FORMAT}")),
        None => prompt.push_str(&format!("The messages above are a conversation to summarize, for the assistant to carry on from.\n\n{FORMAT}")),
    }
    vec![json!({"role": "system", "content": SYSTEM_PROMPT}), json!({"role": "user", "content": prompt})]
}

/// The conversation as text, so the model summarizes it rather than carrying it on.
fn transcript(messages: &[Value]) -> String {
    let mut parts = Vec::new();
    for message in messages {
        let content = message["content"].as_str().unwrap_or_default();
        match message["role"].as_str() {
            Some("user") if message["content"].is_array() => parts.push(format!("[Images the tools gave back]: {}", images(message).count())),
            Some("user") if !content.is_empty() => parts.push(format!("[User]: {content}")),
            Some("assistant") => {
                if !content.is_empty() {
                    parts.push(format!("[Assistant]: {content}"));
                }
                let calls: Vec<String> = message["tool_calls"].as_array().into_iter().flatten().map(|call| {
                    format!("{}({})", call["function"]["name"].as_str().unwrap_or_default(), call["function"]["arguments"].as_str().unwrap_or_default())
                }).collect();
                if !calls.is_empty() {
                    parts.push(format!("[Assistant tool calls]: {}", calls.join("; ")));
                }
            }
            Some("tool") if !content.is_empty() => {
                let cut = content.char_indices().nth(TOOL_RESULT_CHARS).map(|(at, _)| at);
                parts.push(match cut {
                    Some(at) => format!("[Tool result]: {}\n\n[... {} more characters truncated]", &content[..at], content[at..].chars().count()),
                    None => format!("[Tool result]: {content}"),
                });
            }
            _ => {}
        }
    }
    parts.join("\n\n")
}

/// The message that stands for the older messages: their [summary].
pub fn summary_message(summary: &str) -> Value {
    json!({"role": "user", "content": format!("{SUMMARY_PREFIX}{summary}{SUMMARY_SUFFIX}")})
}

fn summary_in(message: &Value) -> Option<&str> {
    let content = message["content"].as_str()?.strip_prefix(SUMMARY_PREFIX)?.strip_suffix(SUMMARY_SUFFIX)?;
    (message["role"] == "user").then_some(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> Value {
        json!({"role": "user", "content": text})
    }

    fn assistant(text: &str) -> Value {
        json!({"role": "assistant", "content": text})
    }

    fn call(command: &str) -> Value {
        json!({"role": "assistant", "content": "", "tool_calls": [{"id": "c", "type": "function",
               "function": {"name": "bash", "arguments": json!({"command": command}).to_string()}}]})
    }

    fn result(text: &str) -> Value {
        json!({"role": "tool", "tool_call_id": "c", "content": text})
    }

    fn shown(data: &str) -> Value {
        json!({"role": "user", "content": [{"type": "text", "text": "The images the tools gave back:"},
               {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{data}")}}]})
    }

    #[test]
    fn about_four_characters_a_token() {
        assert_eq!(tokens(&json!("x".repeat(38))), 10); // 40 with its quotes
    }

    #[test]
    fn the_recent_messages_are_kept_and_the_rest_summarized() {
        let messages = [user(&"a".repeat(400)), assistant("ok"), user("b"), assistant(&"c".repeat(400))];

        let plan = plan(&messages, 100).unwrap();

        assert_eq!(plan, Plan { previous: None, summarize: messages[..3].to_vec(), keep: messages[3..].to_vec() });
    }

    #[test]
    fn a_tool_result_stays_with_its_call() {
        let messages = [user("a"), call("ls"), result(&"x".repeat(400)), assistant("done")];

        let plan = plan(&messages, 100).unwrap();

        assert_eq!(plan.keep, messages[3..]);
        assert_eq!(plan.summarize, messages[..3]);
    }

    #[test]
    fn ending_on_a_long_tool_result_keeps_it_with_its_call() {
        let messages = [user("a"), call("ls"), result(&"x".repeat(400))];

        assert_eq!(plan(&messages, 100).unwrap().keep, messages[1..]);
    }

    #[test]
    fn an_image_counts_the_same_however_large_its_file() {
        let small = shown("iVBORw0");

        assert_eq!(tokens(&shown(&"A".repeat(1_000_000))), tokens(&small));
        let mut without_data = small.clone();
        without_data["content"][1]["image_url"]["url"] = json!("");
        assert_eq!(tokens(&small), without_data.to_string().len().div_ceil(4) + IMAGE_TOKENS);
        assert_eq!(used(&[user("hi"), small.clone()], &[]), tokens(&user("hi")) + tokens(&small) + tokens(&json!([])));
    }

    #[test]
    fn a_tools_images_stay_with_its_call() {
        let messages = [user("a"), call("shot"), result("a picture"), shown("iVBORw0")];

        assert_eq!(plan(&messages, 100).unwrap().keep, messages[1..]);
    }

    #[test]
    fn the_summary_is_told_of_images_without_their_data() {
        let transcript = transcript(&[call("shot"), result("a picture"), shown("iVBORw0"), assistant("A cat.")]);

        assert!(transcript.ends_with("[Tool result]: a picture\n\n[Images the tools gave back]: 1\n\n[Assistant]: A cat."), "{transcript}");
    }

    #[test]
    fn nothing_to_compact_when_it_all_fits_or_cant_be_cut() {
        assert_eq!(plan(&[user("a"), assistant("b")], 1000), None);
        assert_eq!(plan(&[user(&"a".repeat(800))], 100), None);
    }

    #[test]
    fn a_summary_is_folded_into_the_next() {
        let messages = [summary_message("## Facts\n- locker 4821"), user(&"a".repeat(400)), user(&"b".repeat(400))];

        let plan = plan(&messages, 100).unwrap();

        assert_eq!(plan.previous.as_deref(), Some("## Facts\n- locker 4821"));
        assert_eq!((plan.summarize, plan.keep), (messages[1..2].to_vec(), messages[2..].to_vec()));
        let prompt = request(&Plan { previous: Some("old".into()), summarize: vec![user("hi")], keep: vec![] })[1]["content"].to_string();
        assert!(prompt.contains("<previous-summary>\\nold\\n</previous-summary>") && prompt.contains("NEW conversation messages"));
    }

    #[test]
    fn the_model_summarizes_a_transcript_not_a_conversation() {
        let plan = Plan { previous: None, summarize: vec![user("list files"), call("ls"), result(&"f".repeat(2005)), assistant("Two files.")], keep: vec![] };

        let request = request(&plan);

        assert_eq!(request[0]["role"], "system");
        let prompt = request[1]["content"].as_str().unwrap();
        let expected = format!("<conversation>\n[User]: list files\n\n[Assistant tool calls]: bash({{\"command\":\"ls\"}})\n\n\
                                [Tool result]: {}\n\n[... 5 more characters truncated]\n\n[Assistant]: Two files.\n</conversation>", "f".repeat(2000));
        assert!(prompt.starts_with(&expected), "{prompt}");
        assert!(prompt.ends_with("error messages."));
    }

    #[test]
    fn a_summary_message_is_known_as_one() {
        assert_eq!(summary_in(&summary_message("s")), Some("s"));
        assert_eq!(summary_in(&user("s")), None);
    }
}
