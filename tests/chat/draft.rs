//! CHAT-33: feed agy one event at a time, holding the next until the UI catches up.

use super::*;
use std::os::unix::fs::PermissionsExt;

async fn streaming(url: &str) -> App {
    let work = support::prepare_work(&[]);
    let bin = work.path().join("stream-agy");
    let fake = std::fs::read_to_string(support::fake("agy")).unwrap();
    // Keep the supplied CLI's login, models, hooks and conversation handling.
    let (start, _) = fake.split_once("reply=$(mktemp)").expect("agy fake reply section");
    let stream = r#"
n=1
while ! mkdir "$HOME/run$n" 2>/dev/null; do ((++n)); done
for ((i=1; ; i++)); do
    f="$HOME/run$n/$i"
    until [[ -f "$f" ]]; do sleep .03; done
    if [[ $(cat "$f") == fail ]]; then echo "request failed" >&2; exit 1; fi
    jq -c --arg c "$conversation" 'if .step_update then .step_update.conversation_id=$c else .result.conversation_id=$c end' "$f"
    if jq -e '.result' "$f" >/dev/null; then exit 0; fi
done
"#;
    std::fs::write(&bin, format!("{start}{stream}")).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = App::start_with_files(work, "agy", &[("AGY_BIN", bin.to_str().unwrap()), ("OLLAMA_URL", url)]).await;
    app.click_dot().await;
    app
}

async fn event(app: &App, run: usize, index: usize, data: &str) {
    let dir = app.path(&format!("run{run}"));
    assert!(eventually(async || dir.exists()).await,
        "CHAT-33, CHAT-34: expected agy attempt {run} to receive {data}; never started: {:?}, {}", app.on_screen().await, app.report());
    app.write("pending", data);
    std::fs::rename(app.path("pending"), dir.join(index.to_string())).unwrap();
}

async fn delta(app: &App, run: usize, index: usize, chunk: &str) {
    event(app, run, index, &json!({"event":"step_update","step_update":{
        "step_index":1,"step_type":"agent_response","state":"ACTIVE","text_delta":chunk
    }}).to_string()).await;
}

async fn finish(app: &App, run: usize, index: usize, reply: &Value) {
    event(app, run, index, &json!({"event":"result","result":{"status":"SUCCESS","response":reply.to_string(),
        "duration_seconds":2,"num_turns":1,"usage":{"input_tokens":10,"output_tokens":20}}}).to_string()).await;
}

async fn shown(app: &App, sent: &str, yes: &[&str], no: &[&str]) {
    assert!(eventually(async || {
        let screen = app.on_screen().await;
        yes.iter().all(|s| screen.iter().any(|name| name == s))
            && no.iter().chain(["```", "\"say\":", "\"reply\":", "\"type\":"].iter())
                .all(|s| !screen.iter().any(|name| if *s == "Thinking" { name == s } else { name.contains(s) }))
    }).await, "CHAT-5, CHAT-33: {sent}; expected {yes:?}, without {no:?}, JSON or fences; saw {:?}", app.on_screen().await);
}

/// CHAT-33, CHAT-5
#[tokio::test]
async fn draft_lifecycle() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let previous = draft_clears_on_retry_and_only_final_answer_is_saved_and_spoken(&app, 1).await;
    app.click("New conversation").await;
    shown(&app, "opened fresh chat", &["Type a command", "Send"], &[&previous]).await;
    let previous = draft_grows_switches_and_stops(&app, 3).await;
    app.click("New conversation").await;
    shown(&app, "opened fresh chat", &["Type a command", "Send"], &[&previous]).await;
    draft_clears_on_failure(&app, 4).await;
}

async fn draft_grows_switches_and_stops(app: &App, run: usize) -> String {
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let (say, first, title, header, cell) = (word(), word(), word(), word(), word());
    shown(app, &format!("typed {typed} before first delta"), &["Thinking"], &[]).await;
    let start = format!("\x60\x60\x60json\n{{\"say\":\"{say}");
    delta(app, run, 1, &start).await;
    shown(app, &start, &[&say], &["Thinking"]).await;
    let text = format!(r#"","reply":{{"type":"stack","children":[{{"type":"text","text":"{first}"#);
    delta(app, run, 2, &text).await;
    shown(app, &text, &[&first], &[&say, "Thinking"]).await;
    let more = word();
    let table = format!(r#" {more}"}},{{"type":"card","title":"{title}","children":[{{"type":"table","columns":["{header}","B"],"rows":[["{cell}"#);
    delta(app, run, 3, &table).await;
    let grown = format!("{first} {more}");
    let live = [&*grown, &title, &header, &cell];
    let cleared = [&*grown, &title, &header, &cell, "Thinking"];
    shown(app, &table, &live, &[&say, "Thinking"]).await;
    app.click("New conversation").await;
    shown(app, "opened another conversation", &[], &cleared).await;
    app.pick(&typed).await;
    shown(app, &format!("returned to {typed}"), &live, &[&say, "Thinking"]).await;
    app.click("Stop").await;
    shown(app, "stopped agy", &[], &cleared).await;
    // The sidebar title also contains the command; watch only the chat.
    app.click("Hide the sidebar").await;
    typed
}

async fn draft_clears_on_failure(app: &App, run: usize) {
    app.type_in_chat(&word()).await;
    let draft = word();
    let chunk = format!(r#"{{"say":"{draft}"#);
    delta(app, run, 1, &chunk).await;
    shown(app, &chunk, &[&draft], &["Thinking"]).await;
    event(app, run, 2, "fail").await;
    shown(app, "agy exited 1 after partial say", &[], &[&draft, "Thinking"]).await;
}

async fn draft_clears_on_retry_and_only_final_answer_is_saved_and_spoken(app: &App, run: usize) -> String {
    let said = word();
    let here = app.device(HERE);
    let body = json!({"text":said});
    let request = tokio::spawn(async move { here.post("/command", Some(body)).await });
    let rejected = word();
    let chunk = format!(r#"{{"say":"{rejected}"#);
    delta(app, run, 1, &chunk).await;
    shown(app, &chunk, &[&rejected], &["Thinking"]).await;
    finish(app, run, 2, &json!({"say":rejected,"reply":{"type":"image","src":""}})).await;
    let retry = run + 1;
    assert!(eventually(async || app.path(&format!("run{retry}")).exists()).await,
        "CHAT-33: sent invalid image (empty src); expected retry, saw {:?}", app.on_screen().await);
    shown(app, "retry after invalid image", &["Thinking"], &[&rejected]).await;
    let partial = word();
    delta(app, retry, 1, &format!(r#"{{"say":"{partial}"#)).await;
    shown(app, "retry streaming say", &[&partial], &[&rejected, "Thinking"]).await;
    assert!(app.spoken().is_empty() && !app.history().iter().any(|e| e["said"] == said && e.get("reply").is_some()),
        "CHAT-33: before validation expected no speech or saved reply; got {:?}, {:?}", app.spoken(), app.history());
    let spoken = format!("{partial} {}", word());
    let visible = word();
    let answer = json!({"say":spoken,"reply":{"type":"text","text":visible}});
    finish(app, retry, 2, &answer).await;
    let response = request.await.unwrap();
    assert!(eventually(async || !app.on_screen().await.contains(&partial)).await,
        "CHAT-33: validated {answer}; expected partial say {partial} replaced; saw {:?}", app.on_screen().await);
    shown(app, &answer.to_string(), &[&visible], &[&rejected, "Thinking"]).await;
    assert!(eventually(async || app.spoken().trim() == spoken && app.history().iter().any(|e| e["said"] == said && e["reply"] == spoken)).await
        && !json!(app.history()).to_string().contains(&rejected),
        "CHAT-33: rejected {rejected}, validated {answer}; expected only validated speech and history; got {:?}, {:?}, response {response:?}", app.spoken(), app.history());
    visible
}

mod notes;
mod harnesses;
