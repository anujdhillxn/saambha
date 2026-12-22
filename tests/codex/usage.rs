use super::*;

async fn exchange_with_usage(app: &App, home: &Path, message: &str) -> String {
    let (input, read, output) = (between(300, 500, 1), between(100, 200, 2), between(200, 300, 3));
    let counts = format!("{} {read} {output}", input + read);
    std::fs::write(home.join("codex_usage"), &counts).unwrap();
    let thread = exchange(app, home, message).await;
    let sent = format!("sent {message:?} on {thread}, adding {counts} (input, cached, output) to thread totals");
    let expected = json!({"input_tokens":input, "cache_read_tokens":read, "output_tokens":output, "cache_write_tokens":0});
    support::check_usage(app, message, &sent, expected).await;
    thread
}

/// CHAT-14, CHAT-27: the fake reports running thread totals with cached tokens included in input.
#[tokio::test]
async fn codex_usage_is_per_message_and_a_branch_copies_the_thread() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let (app, settings) = start_codex(home, &format!("gpt-{}", word()), &[]).await;
    std::fs::write(home.join("codex_cumulative"), "").unwrap();
    let command = word();
    let first = format!("run:{command}");
    let source = exchange_with_usage(&app, home, &first).await;
    for message in [word(), word()] {
        let current = exchange_with_usage(&app, home, &message).await;
        assert_eq!(current, source, "CHAT-27: typed {message:?}; expected thread {source}; got {current}");
    }
    let original_id = app.history()[0]["session"].as_str().unwrap().to_owned();

    let (branch_request, answer, branch) = (word(), word(), word());
    let reply = json!({"say":answer, "branch":branch});
    std::fs::write(home.join("codex_reply"), reply.to_string()).unwrap();
    app.type_in_chat(&branch_request).await;
    let sent = format!("started with {first:?}, sent {branch_request:?} on {source}, answered {reply}");
    assert!(replied(&app, &branch).await, "CHAT-14: {sent}; expected the copy to answer {branch:?}; got {:?}", app.on_screen().await);
    let calls = runs(home);
    assert_eq!(calls.len(), 5, "CHAT-14: {sent}; expected exactly five messages; got {calls:?}");
    let copy = &calls[4];
    assert_ne!(copy["thread"], source, "CHAT-14: {sent}; expected a separate thread; got {copy}");
    let history = copy["history"].as_str().unwrap_or_default();
    assert!(history.contains("local_shell_call") && history.contains(&format!("echo {command}")) && history.contains(&branch_request) && history.contains(&answer),
        "CHAT-14: {sent}; expected the copy's prior thread history to include the command and latest exchange; got {history:?}");

    let follow = word();
    let continued = exchange(&app, home, &follow).await;
    assert_eq!(copy["thread"], continued, "CHAT-14: {sent}, typed {follow:?} in the shown chat; expected the copy; got {continued}");

    let mut reopened: Vec<_> = settings.iter().map(|(k,v)| (k.as_str(), v.as_str())).collect();
    reopened.push(("OPEN_CONVERSATION", &original_id));
    let app = app.restart(&reopened).await;
    show_chat(&app).await;
    assert!(eventually(async || {
        let shown = app.on_screen().await;
        shown.iter().any(|s| s.contains(&answer)) && !shown.iter().any(|s| s.contains(&follow) || s.contains(&branch))
    }).await, "CHAT-14: {sent}, reopened {original_id}; expected {answer:?} without the copy's messages; got {:?}", app.on_screen().await);
    let last = word();
    let original = exchange_with_usage(&app, home, &last).await;
    let calls = runs(home);
    let history = calls.last().unwrap()["history"].as_str().unwrap_or_default();
    assert!(original == source && history.contains(&answer) && !history.contains(&follow),
        "CHAT-14: {sent}, typed {follow:?} in the copy then {last:?} in the original; expected {source} without {follow:?}; got {original} with {history:?}");

    let (request, unsent) = (word(), word());
    let reply = json!({"say":word(), "branch":unsent});
    std::fs::write(home.join("codex_mode"), "fail-fork").unwrap();
    std::fs::write(home.join("codex_reply"), reply.to_string()).unwrap();
    app.type_in_chat(&request).await;
    let sent = format!("typed {request:?}, replied {reply}, Codex rejected the fork");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| {
        let text = s.to_lowercase();
        (text.contains("branch") || text.contains("fork")) &&
            ["fail", "error", "unable", "couldn", "cannot", "could not", "didn", "can’t", "can't"].iter().any(|s| text.contains(s))
    })).await, "CHAT-14: {sent}; expected a visible fork failure; got {:?}", app.on_screen().await);
    let after = word();
    let thread = exchange(&app, home, &after).await;
    assert_eq!(thread, source, "CHAT-14: {sent}, then {after:?}; expected the source thread; got {thread}");
    assert_eq!(runs_given(home, &unsent), 0, "CHAT-14: {sent}; expected no branch message sent; got {:?}", runs(home));
}
