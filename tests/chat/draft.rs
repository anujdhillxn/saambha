//! CHAT-33: feed agy one event at a time, holding the next until the UI catches up.

use super::*;
use std::os::unix::fs::PermissionsExt;

async fn streaming(url: &str) -> App {
    streaming_in(url, support::prepare_work(&[]), &[]).await
}

async fn streaming_in(url: &str, work: tempfile::TempDir, extra: &[(&str, &str)]) -> App {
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
    let mut env = extra.to_vec();
    env.extend([("AGY_BIN", bin.to_str().unwrap()), ("OLLAMA_URL", url)]);
    let app = App::start_with_files(work, "agy", &env).await;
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
    // The sidebar title also contains the command; watch only the chat.
    app.click("Hide the sidebar").await;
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
    let request = tokio::spawn(async move { here.post("/commands", Some(body)).await });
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

/// COMP-5, CHAT-33
#[tokio::test]
async fn flat_draft() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    app.type_in_chat(&word()).await;
    let [a,b,c,d,x,y,z] = std::array::from_fn(|_| word());
    let root = json!({"children":[{"type":"text","text":a},{"type":"text","id":x},
        {"type":"text","text":b},{"type":"stack","id":y}]});
    let start = format!(r#"{{"reply":[{root},"#);
    delta(&app,1,1,&start).await;
    shown(&app,&format!("COMP-5: {start}"), &[&a,&b], &[&x,&y]).await;
    let png = app.path("slot.png");
    assert!(eventually(async || {
        let mut cmd = std::process::Command::new("python3");
        cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"),"/support/screen.py"))
            .arg(app.pid().to_string()).arg("slot").arg(&png).args([&a,&b]);
        app.apply_display_env(&mut cmd);
        cmd.status().unwrap().success()
    }).await,"COMP-5 CHAT-33: sent {start}; expected visible skeleton between {a} and {b}, found none ({png:?})");
    let fill = json!({"id":x,"text":c});
    let branch = json!({"id":y,"children":[{"type":"card","title":word(),"id":z}]});
    let more = format!("{fill},{branch},");
    delta(&app,1,2,&more).await;
    shown(&app,&format!("COMP-5: {start}{more}"), &[&a,&b,&c], &[&x,&y,&z]).await;
    let leaf = json!({"id":z,"type":"card","children":[{"type":"text","text":d}]});
    let say = word();
    delta(&app,1,3,&format!(r#"{leaf}],"say":"{say}"}}"#)).await;
    let reply = json!({"reply":[root,fill,branch,leaf],"say":say});
    shown(&app,&format!("COMP-5: streaming {reply}"), &[&a,&b,&c,&d], &[&x,&y,&z]).await;
    finish(&app,1,4,&reply).await;
    shown(&app,&format!("COMP-5: finished {reply}"), &[&a,&b,&c,&d,"Send"], &["Stop"]).await;
    assert!(eventually(async || app.history().iter().any(|e| [ &a,&b,&c,&d ].iter().all(|s| e["details"].to_string().contains(*s)))).await,
        "COMP-5 CHAT-33: expected all leaves saved for {reply}, got {:?}",app.history());
}

/// COMP-5
#[tokio::test]
async fn flat_validation() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let id = word();
    let root = json!({"children":[{"type":"text","id":id}]});
    for (i,bad) in [
        json!([root,{"id":id,"text":word()},{"id":word(),"text":word()}]),
        json!([root,{"id":id,"type":"badge","label":word()}]),
        json!([{"children":[{"id":id,"type":"stack"}]},{"id":id,"children":[{"id":id,"type":"stack"}]}]),
        json!([root]),json!([])
    ].into_iter().enumerate() {
        app.type_in_chat(&word()).await;
        let run = 2*i+1;
        finish(&app,run,1,&json!({"say":word(),"reply":bad})).await;
        assert!(eventually(async || app.path(&format!("run{}",run+1)).exists()).await,
            "COMP-5: expected rejection and retry for {bad}; got {:?}",app.on_screen().await);
        let ok = word();
        finish(&app,run+1,1,&json!({"say":ok,"reply":[{"type":"text","text":ok}]})).await;
        shown(&app,&format!("COMP-5: corrected {bad}"), &[&ok,"Send"], &["Stop"]).await;
    }
}

/// COMP-5, COMP-6
#[tokio::test]
async fn live_nested_and_flat() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let out = app.path(".local/share/saambha/out");
    std::fs::create_dir_all(&out).unwrap();
    let [nested, flat, frozen, default] = std::array::from_fn(|_| out.join(format!("{}.json", word())));
    let [n0, f0, n1, f1, n2, f2, fixed, implicit, edited, changed] = std::array::from_fn(|_| word());
    let write = |path: &std::path::Path, value: &str| {
        std::fs::write(path, json!({"type":"text","text":value}).to_string()).unwrap();
    };
    write(&nested, &n0);
    write(&flat, &f0);
    write(&frozen, &fixed);
    write(&default, &implicit);
    let first = json!({"say":word(),"reply":{"type":"stack","children":[
        {"type":"ref","live":true,"path":nested}, {"type":"ref","live":false,"path":frozen}]}});
    let second = json!({"say":word(),"reply":[{"children":[
        {"type":"ref","live":true,"path":flat}, {"type":"ref","path":default}]}]});
    let sent = format!("COMP-6: {first} then {second}");
    app.type_in_chat(&word()).await;
    finish(&app, 1, 1, &first).await;
    shown(&app, &sent, &[&n0, &fixed, "Send"], &["Stop"]).await;
    app.type_in_chat(&word()).await;
    finish(&app, 2, 1, &second).await;
    shown(&app, &sent, &[&n0, &fixed, &f0, &implicit, "Send"], &["Stop"]).await;

    write(&frozen, &edited);
    write(&default, &changed);
    write(&nested, &n1);
    write(&flat, &f1);
    let current = [&*n1, &f1, &fixed, &implicit];
    let absent = [&*n0, &f0, &edited, &changed];
    shown(&app, &format!("{sent}, rewrote files"), &current, &absent).await;
    for path in [&nested, &flat] {
        std::fs::write(path, "{").unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    shown(&app, &format!("{sent}, malformed JSON"), &current, &absent).await;

    for (path, value) in [(&nested, &n2), (&flat, &f2)] {
        let temp = out.join(word());
        write(&temp, value);
        std::fs::rename(temp, path).unwrap();
    }
    let updated = format!("{sent}, atomic replacement");
    let latest = [&*n2, &f2, &fixed, &implicit];
    let absent = [&*n0, &f0, &n1, &f1, &edited, &changed];
    shown(&app, &updated, &latest, &absent).await;
    assert!(eventually(async || {
        let history = app.history();
        history.len() == 2 && history[0]["details"].to_string().contains(&n2)
            && history[1]["details"].to_string().contains(&f2)
    }).await, "{updated}: expected saved snapshots {n2} then {f2}; got {:?}", app.history());
    let session = app.history()[0]["session"].as_str().unwrap().to_owned();
    for path in [&nested, &flat] {
        std::fs::remove_file(path).unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    shown(&app, &format!("{sent}, deleted live files"), &latest, &absent).await;
    let app = app.restart(&[("OPEN_CONVERSATION", &session)]).await;
    shown(&app, &format!("{sent}, restarted without live files"), &latest, &absent).await;
}
mod actions;

/// COMP-22, CHAT-33
#[tokio::test]
async fn markdown_rows_arrive_before_validation() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    app.type_in_chat(&word()).await;
    let [a,b,c,d,e,f] = std::array::from_fn(|_| word());
    let start = format!(r#"{{"reply":{{"type":"text","text":"|{a}|{b}|\n|---|---|\n|{c}|{d}|\n"#);
    delta(&app,1,1,&start).await;
    shown(&app,&format!("COMP-22: {start}"), &[&a,&b,&c,&d], &[&e,&f]).await;
    let row = format!(r#"|{e}|{f}|\n"#);
    delta(&app,1,2,&row).await;
    shown(&app,&format!("COMP-22: {start}{row}"), &[&a,&b,&c,&d,&e,&f], &[]).await;
}
mod messages;
