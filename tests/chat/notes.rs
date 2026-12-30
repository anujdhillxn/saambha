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
