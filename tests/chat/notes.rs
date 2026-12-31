use super::*;

async fn step(app: &App, run: usize, index: usize, number: usize, state: &str, body: Value) {
    let mut update = body;
    update["step_index"] = json!(number);
    update["state"] = json!(state);
    update["step_type"] = json!(if update.get("text_delta").is_some() {
        "agent_response"
    } else {
        "tool"
    });
    event(app, run, index, &json!({"event":"step_update","step_update":update}).to_string()).await;
}

pub(super) async fn activity(app: &App, sent: &str, ordered: &[&str], absent: &[&str]) {
    assert!(eventually(async || {
        let screen = app.on_screen().await.join("\n");
        let mut rest = screen.as_str();
        for item in ordered {
            let Some((_, tail)) = rest.split_once(item) else { return false };
            rest = tail;
        }
        absent.iter().chain(["```","\"say\"", "\"reply\"", "\"type\"", "\"fields\""].iter()).all(|s| !screen.contains(s))
    }).await, "CHAT-33, CHAT-34: {sent}; expected {ordered:?} in order without {absent:?}, raw JSON or fences; saw {:?}", app.on_screen().await);
}

/// CHAT-34, CHAT-33, CHAT-5
#[tokio::test]
async fn live_notes_follow_tools_and_conversations() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let said = word();
    let here = app.device(HERE);
    let request = tokio::spawn(async move { here.post("/commands", Some(json!({"text":said}))).await });
    let first = format!("Checking {}", word());
    delta(&app, 1, 1, &first).await;
    activity(&app, "first ACTIVE prose delta", &[&first], &[]).await;
    let more = format!(" for {}", word());
    delta(&app, 1, 2, &more).await;
    let grown = format!("{first}{more}");
    activity(&app, "second ACTIVE prose delta", &[&grown], &[]).await;
    step(&app,1,3,1,"DONE",json!({"text_delta":"."})).await;
    let draft = word();
    let partial = format!(r#"{{"reply":{{"type":"text","text":"{draft}"#);
    step(&app, 1, 4, 2, "ACTIVE", json!({"text_delta":partial})).await;
    shown(&app, &partial, &[&draft], &["Thinking"]).await;

    let tool = word();
    let command = json!({"tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":format!("echo {tool}")}}});
    step(&app,1,5,3,"ACTIVE",command.clone()).await;
    let sent = format!("{partial} followed by ACTIVE {command}");
    activity(&app, &sent, &[&tool], &[&draft, "Thinking"]).await;
    step(&app,1,6,3,"DONE",command).await;
    let next = format!("Found {}", word());
    step(&app,1,7,4,"DONE",json!({"text_delta":next})).await;
    let live = [&*grown, &tool, &next];
    activity(&app,"prose, echo tool, then prose",&live,&[]).await;

    let spoken = word();
    let visible = word();
    let answer = json!({"say":spoken,"reply":{"type":"text","text":visible}});
    step(&app,1,8,5,"DONE",json!({"text_delta":answer.to_string()})).await;
    activity(&app,&answer.to_string(),&[&visible],&[&spoken]).await;
    activity(&app,"JSON draft after notes",&live,&[&spoken]).await;
    finish(&app,1,9,&answer).await;
    let response = request.await.unwrap();
    activity(&app,"validated reply",&[&visible],&[&first,&next,&draft,&tool,"Thinking"]).await;
    assert!(eventually(async || app.spoken().trim() == spoken && app.history().iter().any(|e| e["reply"] == spoken)).await,
        "CHAT-34: notes {live:?}, answer {answer}; expected only final speech and saved reply; got {:?}, {:?}, response {response:?}", app.spoken(), app.history());

    app.click("New conversation").await;
    activity(&app,"opened fresh conversation",&["Type a command","Send"],&[&visible]).await;
    let typed = format!("{} {}",word(),word());
    app.type_in_chat(&typed).await;
    let note = format!("Looking up {}", word());
    step(&app,2,1,1,"DONE",json!({"text_delta":note})).await;
    let draft = word();
    let hidden = word();
    let fenced = format!("\x60\x60\x60json\n{}\n\x60\x60\x60",json!({"say":hidden,"reply":{"type":"text","text":draft}}));
    step(&app,2,2,2,"ACTIVE",json!({"text_delta":fenced})).await;
    activity(&app,&fenced,&[&draft],&[&hidden]).await;
    activity(&app,&fenced,&[&note],&[&hidden]).await;
    app.click("New conversation").await;
    activity(&app,"switched away",&["Send"],&[&note,&draft]).await;
    app.pick(&typed).await;
    activity(&app,&format!("returned to {typed}"),&[&note],&[&hidden]).await;
    app.click("Stop").await;
    activity(&app,"stopped agy",&[&typed],&[&note,&draft,"Thinking"]).await;
    for text in [&first,&next,&note] {
        assert!(!app.history().iter().any(|e| ["said","reply"].iter().any(|key| e[*key].to_string().contains(text))) && !app.spoken().contains(text),
            "CHAT-34: intermediate note {text:?} should not be saved as a chat message or spoken; got {:?}, {:?}",app.history(),app.spoken());
    }
}

async fn point_activity(app: &App, action: &str, target: &str) {
    let seen = std::cell::RefCell::new(String::new());
    assert!(eventually(async || {
        let out = desktop(app.pid(), &[action, target]).await;
        seen.replace(format!("{out:?}"));
        out.status.success()
    }).await, "CHAT-44: expected {action} on {target:?}; when checking wrapping, painted lines must match source lines without soft wraps; got {seen:?}, screen {:?}", app.on_screen().await);
}

async fn copied(app: &App, expected: &str, when: &str) {
    let out = desktop(app.pid(), &["copy-selection"]).await;
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected,
        "CHAT-5, CHAT-44: {when}; dragged across unwrapped activity and pressed Ctrl+C; expected original line breaks, got {out:?}");
}

/// CHAT-5, CHAT-34, CHAT-44
#[tokio::test]
async fn activity_selection_survives_updates_and_hover_command_is_copyable() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let here = app.device(HERE);
    let request = tokio::spawn(async move { here.post("/commands", Some(json!({"text":word()}))).await });
    let note = format!("/tmp/{}\n{}", word().repeat(36), word());
    step(&app, 1, 1, 1, "DONE", json!({"text_delta":note})).await;
    point_activity(&app, "hover-activity", &note).await;
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    point_activity(&app, "drag-activity", &note).await;

    let marker = word();
    let line = format!("echo {marker} {}\necho {}", word().repeat(36), word());
    let tool = json!({"tool_name":"run_command","tool_info":{"name":"run_command",
        "parameters":{"CommandLine":line,"Description":marker}}});
    step(&app, 1, 2, 2, "ACTIVE", tool.clone()).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&marker))).await,
        "CHAT-5: sent {tool}; expected live command description; got {:?}", app.on_screen().await);
    copied(&app, &note, "after a new tool appeared").await;
    point_activity(&app, "hover-activity", &marker).await;
    point_activity(&app, "drag-activity", &line).await;
    copied(&app, &line, "after hovering the command description and moving onto the full command").await;
    point_activity(&app, "visible-activity", &line).await;
    request.abort();
}

async fn row_copy(app: &App, marker: &str, expected: &str, phase: &str) {
    app.pointer_away().await;
    point_activity(app, "hover-activity", marker).await;
    let case = format!("CHAT-37, CHAT-44: {phase}, hovered {marker:?}, expected row Copy for {expected:?}");
    assert!(eventually(async || {
        let labels = app.on_screen().await;
        labels.iter().any(|s| s == "Copy") && !labels.iter().any(|s|
            matches!(s.as_str(), "Branch from here" | "Use again" | "Steer" | "Edit" | "Remove"))
    }).await, "{case} without message actions; saw {:?}", app.on_screen().await);
    let (target, kind) = if marker == expected { (marker, "row") } else { (expected, "command") };
    if kind == "command" {
        point_activity(app, "hover-activity", target).await;
    }
    let fade = desktop(app.pid(), &["fade-activity", target, kind]).await;
    assert!(fade.status.success(),
        "{case}; expected overflowing {kind} to fade before Copy without ellipsis or horizontal scrolling; got {fade:?}");
    for action in ["walk-to-button", "click"] {
        let out = desktop(app.pid(), &[action, "Copy"]).await;
        assert!(out.status.success(), "{case}; {action} failed: {out:?}, {:?}", app.on_screen().await);
    }
    assert!(eventually(async || messages::clipboard(app, marker) == expected).await,
        "{case}; clipboard held {:?}", messages::clipboard(app, marker));
}

/// CHAT-5, CHAT-37, CHAT-44, HIST-1, API-13
#[tokio::test]
async fn row_copy_retains_full_command() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let prompt = word();
    app.type_in_chat(&prompt).await;
    let note = format!("/tmp/{}\n{}", word().repeat(36), word());
    step(&app, 1, 1, 1, "DONE", json!({"text_delta":note})).await;
    let marker = word();
    let line = format!("echo {marker} {}\necho {}", word().repeat(36), word());
    let tool = json!({"tool_name":"run_command","tool_info":{"name":"run_command",
        "parameters":{"CommandLine":line,"Description":marker}}});
    step(&app, 1, 2, 2, "ACTIVE", tool.clone()).await;
    row_copy(&app, &marker, &line, "live").await;
    row_copy(&app, &note, &note, "live note").await;
    step(&app, 1, 3, 2, "DONE", tool).await;
    let answer = word();
    let response = json!({"say":word(),"reply":{"type":"text","text":answer}});
    step(&app, 1, 4, 3, "DONE", json!({"text_delta":response.to_string()})).await;
    finish(&app, 1, 5, &response).await;
    shown(&app, &prompt, &[&answer], &["Stop"]).await;
    let session = app.history()[0]["session"].as_str().unwrap().to_owned();
    completed_copy(&app, &session, &marker, &line, "completed").await;
    let app = app.restart(&[("OPEN_CONVERSATION", &session)]).await;
    shown(&app, &prompt, &[&answer], &["Stop"]).await;
    completed_copy(&app, &session, &marker, &line, "after restart").await;
}

async fn completed_copy(app: &App, session: &str, marker: &str, line: &str, phase: &str) {
    let path = format!("/conversations/{session}/exchanges");
    let (status, page) = app.device(HERE).get(&path).await;
    let exchange = &page["entries"][0];
    assert!(exchange["steps"].as_array().is_some_and(|s| s.len() == 1 && s[0].as_str().is_some_and(|v| v.contains(marker)))
        && exchange["step_commands"] == json!([line]),
        "API-13, HIST-1: {phase} GET {path}, expected description {marker} aligned with command {line:?}; got {status} {page}");
    let _ = desktop(app.pid(), &["click-prefix", "1 step"]).await;
    row_copy(app, marker, line, phase).await;
}

/// HIST-1, CHAT-44, CHAT-37, API-13
#[tokio::test]
async fn description_only_history_copies_the_original_step() {
    let session = word();
    let description = format!("Read /tmp/{}", word().repeat(36));
    let answer = word();
    let history = json!({"session":session,"time":1700000000,"said":word(),"reply":answer,
        "steps":[description]});
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &[history]).await;
    shown(&app, &session, &[&answer], &[]).await;
    let path = format!("/conversations/{session}/exchanges");
    let (status, page) = app.device(HERE).get(&path).await;
    let exchange = &page["entries"][0];
    assert!(exchange["steps"] == json!([description])
        && exchange.get("step_commands").is_none_or(|v| v == &json!([null])),
        "API-13, HIST-1: GET {path} expected {description:?} with absent commands or [null], got {status} {page}");
    let _ = desktop(app.pid(), &["click-prefix", "1 step"]).await;
    row_copy(&app, &description, &description, "description-only history").await;
}
