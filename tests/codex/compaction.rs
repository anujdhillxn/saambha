use super::*;

/// What the fake's compactions recorded, oldest first: {event: started|refused|finished|exited, outcome, thread,
/// models, args, cwd, codex_home}.
fn compaction_events(home: &Path) -> Vec<Value> {
    std::fs::read_to_string(home.join("codex_compactions.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// The compactions tried (started or refused).
fn compactions(home: &Path) -> Vec<Value> {
    compaction_events(home).into_iter().filter(|e| e["event"] == "started" || e["event"] == "refused").collect()
}

/// Whether the [n]th compaction tried has settled: refused, finished, or its server gone since.
fn compaction_settled(home: &Path, n: usize) -> bool {
    let events = compaction_events(home);
    let Some(at) = events.iter().enumerate().filter(|(_, e)| e["event"] == "started" || e["event"] == "refused").map(|(i, _)| i).nth(n - 1) else { return false };
    events[at]["event"] == "refused" || events[at + 1..].iter().any(|e| e["event"] == "finished" || e["event"] == "exited")
}

/// Makes the fake's next turns use one model request per entry of [requests] (input tokens), of [window].
fn requests(home: &Path, requests: &[u64], window: u64) {
    std::fs::write(home.join("codex_requests"), requests.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(" ")).unwrap();
    std::fs::write(home.join("codex_window"), window.to_string()).unwrap();
}

/// Whether the context bar comes to show [used] of [window] tokens.
async fn bar_reads(app: &App, used: u64, window: u64) -> bool {
    eventually(async || context_bar(app).await.and_then(|b| bar_tokens(&b)).is_some_and(|(u, w)| near(u, used as f64) && near(w, window as f64))).await
}

/// Whether the context bar shows [used] of [window] now.
async fn bar_is(app: &App, used: u64, window: u64) -> bool {
    context_bar(app).await.and_then(|b| bar_tokens(&b)).is_some_and(|(u, w)| near(u, used as f64) && near(w, window as f64))
}

/// Whether the chat shows the Compacting activity (CHAT-5).
async fn compacting(app: &App) -> bool {
    app.on_screen().await.iter().any(|s| s.contains("Compacting"))
}

/// Clicks the context bar and waits for the [n]th compaction to end and Compacting to clear; [why] for messages.
async fn click_compact(app: &App, home: &Path, n: usize, why: &str) {
    app.click("Context").await;
    assert!(eventually(async || compaction_settled(home, n)).await,
        "CHAT-4, CHAT-18: {why}; clicked the context bar; expected Codex asked to compact (compaction {n}); the fake recorded {:?}", compaction_events(home));
    assert!(eventually(async || !compacting(app).await).await, "CHAT-5: {why}; the compaction ended; expected Compacting to clear; on screen: {:?}", app.on_screen().await);
}

/// What's wrong with compaction [event] for [thread] on [model], in CODEX_HOME [home] and workspace [cwd] (CHAT-18).
fn wrong_compaction(event: &Value, thread: &str, model: &str, home: &Path, cwd: &Value) -> Option<String> {
    let given: Vec<String> = event["models"].as_array().map(|m| m.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
    if event["thread"] != thread {
        return Some(format!("compacted thread {} instead of the conversation's {thread}", event["thread"]));
    }
    if !given.iter().any(|m| m == model) && !names_model(&args(event), model) {
        return Some(format!("not given the conversation's model {model} (given {given:?}, args {})", event["args"]));
    }
    if event["codex_home"] != home.to_str().unwrap() || event["cwd"] != *cwd {
        return Some(format!("ran in CODEX_HOME {} at {}, not the conversation's {} at {cwd}", event["codex_home"], event["cwd"], home.display()));
    }
    None
}

/// CHAT-3, CHAT-18: the bar shows the turn's last model request (from the rollout's token_count, with its
/// effective window), not the thread's cumulative usage the CLI reports, including after a tool call.
#[tokio::test]
async fn codex_context_bar_reads_the_last_request_not_cumulative_usage() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[]).await;
    let window = between(150_000, 400_000, 10);
    let (first, last) = (between(10_000, 30_000, 11), between(50_000, 90_000, 12));
    requests(home.path(), &[first, last], window);
    let typed = format!("{} {}", word(), word());
    exchange(&app, home.path(), &typed).await;
    assert!(bar_reads(&app, last, window).await,
        "CHAT-3: ran {typed:?} on codex; its turn made two model requests of {first} then {last} input tokens with an effective window of {window} (rollout token_count last_token_usage / model_context_window), turn.completed reporting the cumulative {}; expected the bar to show {last} of {window}; got {:?}", first + last, context_bar(&app).await);

    let next = between(20_000, 45_000, 13);
    requests(home.path(), &[between(1_000, 9_000, 14), next], window);
    let typed = format!("{} run:{}", word(), word());
    exchange(&app, home.path(), &typed).await;
    assert!(bar_reads(&app, next, window).await,
        "CHAT-3: then ran {typed:?} (a tool call), whose last request used {next} input tokens of {window}, cumulative usage now far more; expected the bar to show {next} of {window}; got {:?}", context_bar(&app).await);
}

/// CHAT-3: after a measured turn, a turn Codex gives no request size for shows that turn's combined input,
/// not the earlier turn's request, even beyond the window.
#[tokio::test]
async fn codex_context_bar_shows_a_turns_combined_input_without_a_request_size_even_beyond_the_window() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[]).await;
    let window = between(150_000, 250_000, 15);
    let measured = between(20_000, 60_000, 16);
    requests(home.path(), &[measured], window);
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(bar_reads(&app, measured, window).await, "CHAT-3: ran a turn whose request used {measured} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);

    // No fresh token_count. The CLI's cumulative total (CHAT-27) increases by more than a window.
    std::fs::remove_file(home.path().join("codex_requests")).unwrap();
    let combined = between(300_000, 500_000, 17);
    std::fs::write(home.path().join("codex_usage"), format!("{} 0 0", measured + combined)).unwrap();
    let typed = format!("{} {}", word(), word());
    exchange(&app, home.path(), &typed).await;
    let shows = async || context_bar(&app).await.and_then(|b| bar_tokens(&b)).is_some_and(|(u, w)| near(u, combined as f64) && (near(w, window as f64) || near(w, FALLBACK)));
    assert!(eventually(shows).await,
        "CHAT-3: after a turn measured at {measured} of {window}, ran {typed:?}, for which Codex gave no request size, only the running total increasing by {combined} (over the window); expected the bar to show {combined} (unclamped) of {window} or 272K; got {:?}", context_bar(&app).await);
}

/// CHAT-4, CHAT-18, CHAT-5, CHAT-3: clicking the bar compacts the conversation's thread on its model, through
/// the configured Codex in the same home and workspace, showing Compacting until it completes and keeping
/// the bar until then; then the compacting turn's own size (not cumulative), with no prompt or reply added,
/// kept across restarts; the next message carries on the same thread.
#[tokio::test]
async fn clicking_the_codex_context_bar_compacts_its_thread() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, settings) = start_codex(home.path(), &model, &[("AUTO_COMPACT", "0.95")]).await;
    let window = between(150_000, 400_000, 20);
    let used = between(30_000, 60_000, 21);
    requests(home.path(), &[used], window);
    let typed = format!("{} {}", word(), word());
    let thread = exchange(&app, home.path(), &typed).await;
    assert!(bar_reads(&app, used, window).await, "CHAT-3: ran {typed:?} using {used} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);
    let exec_runs = runs(home.path()).len();

    let (compacted, new_window, total) = (between(2_000, 9_000, 22), between(150_000, 400_000, 23), between(500_000, 900_000, 24));
    std::fs::write(home.path().join("codex_compact_usage"), format!("{compacted} {new_window} {total}")).unwrap();
    std::fs::write(home.path().join("codex_compact"), "hold").unwrap();
    app.click("Context").await;
    assert!(eventually(async || !compactions(home.path()).is_empty()).await,
        "CHAT-4, CHAT-18: clicked the context bar on codex; expected the configured Codex asked to compact; the fake recorded {:?}", compaction_events(home.path()));
    assert!(eventually(async || compacting(&app).await).await,
        "CHAT-4, CHAT-5: clicked the context bar; the compaction is still running; expected the chat to show Compacting; on screen: {:?}", app.on_screen().await);
    assert!(bar_is(&app, used, window).await,
        "CHAT-18: the compaction was accepted but hasn't completed; expected the bar still at {used} of {window}; got {:?}", context_bar(&app).await);
    let exec = runs(home.path()).last().cloned().unwrap();
    if let Some(wrong) = wrong_compaction(&compactions(home.path())[0], &thread, &model, home.path(), &exec["cwd"]) {
        panic!("CHAT-18: clicked the context bar of a conversation on thread {thread}, model {model}; expected that thread compacted on that model in its CODEX_HOME and workspace; {wrong}");
    }

    std::fs::write(home.path().join("compact_go"), "").unwrap();
    assert!(bar_reads(&app, compacted, new_window).await,
        "CHAT-4, CHAT-18, CHAT-3: the compacting turn completed, its own size {compacted} input of {new_window} (cumulative {total}); expected the bar to show {compacted} of {new_window}; got {:?}", context_bar(&app).await);
    assert!(eventually(async || !compacting(&app).await).await, "CHAT-5: compaction finished; expected Compacting to clear; on screen: {:?}", app.on_screen().await);
    assert_eq!(runs(home.path()).len(), exec_runs, "CHAT-4, CHAT-18: compacting by click; expected no prompt run; codex exec ran {:?}", &runs(home.path())[exec_runs..]);
    let shown = app.on_screen().await;
    assert!(shown.iter().any(|s| s.contains(&typed)) && shown.iter().filter(|s| s.starts_with("You said: ")).count() == 1,
        "CHAT-4: compacted after one exchange ({typed:?}); expected the visible history kept, with no chat exchange added; on screen: {shown:?}");

    let borrowed: Vec<(&str, &str)> = settings.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = app.restart(&borrowed).await;
    show_chat(&app).await;
    assert!(bar_reads(&app, compacted, new_window).await, "CHAT-4: compacted to {compacted} of {new_window}, then restarted; expected the bar kept; got {:?}", context_bar(&app).await);
    let typed = format!("{} {}", word(), word());
    let after = exchange(&app, home.path(), &typed).await;
    assert_eq!(after, thread, "CHAT-4, CHAT-18: compacted thread {thread}; expected the next message {typed:?} to carry on it; it ran on {after}");
}

/// CHAT-18, CHAT-4, CHAT-3: with Codex replaying an earlier turn's reading on resume, only the compacting turn's
/// own size counts: its input, or with input 0 or absent its per-turn total, never the cumulative total; a
/// compaction that fails, is refused, or gives no fresh size keeps the reading; the session carries on.
#[tokio::test]
async fn codex_compaction_reads_only_the_compacting_turns_own_size_and_keeps_it_otherwise() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[("AUTO_COMPACT", "0.95")]).await;
    let window = between(150_000, 400_000, 60);
    let used = between(30_000, 60_000, 61);
    requests(home.path(), &[used], window);
    let thread = exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(bar_reads(&app, used, window).await, "CHAT-3: ran a message using {used} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);
    let (stale, stale_window) = (between(70_000, 120_000, 62), between(150_000, 400_000, 63));
    std::fs::write(home.path().join("codex_resume_usage"), format!("{stale} {stale_window}")).unwrap();
    let replay = format!("Codex replays an earlier turn's reading ({stale} of {stale_window}) on resuming the thread");

    // Unmeasured, failed and refused compactions first: the reading stays at the message's.
    let mut reading = (used, window);
    let kept = async |mode: &str, how: &str, reading: (u64, u64)| {
        let n = compactions(home.path()).len() + 1;
        std::fs::write(home.path().join("codex_compact"), mode).unwrap();
        let why = format!("bar at {} of {}; {replay}; the compaction {how}", reading.0, reading.1);
        click_compact(&app, home.path(), n, &why).await;
        assert!(bar_is(&app, reading.0, reading.1).await,
            "CHAT-18, CHAT-4: {why}; expected the reading kept (not the replayed {stale} of {stale_window}); got {:?}", context_bar(&app).await);
    };
    kept("no-usage", "completed with no size of its own", reading).await;
    kept("fail", "failed", reading).await;
    kept("reject", "was refused", reading).await;

    // Measured: input 0, then input absent, with a positive per-turn total.
    std::fs::write(home.path().join("codex_compact"), "").unwrap();
    for (input, salt) in [("0", 64), ("-", 66)] {
        let (total, new_window, cumulative) = (between(5_000, 20_000, salt), between(150_000, 400_000, salt + 1), between(500_000, 900_000, salt));
        std::fs::write(home.path().join("codex_compact_usage"), format!("{input} {new_window} {cumulative} {total}")).unwrap();
        let how = if input == "0" { "input 0" } else { "no input count" };
        let why = format!("{replay}; the compacting turn completed with {how}, per-turn total {total} of {new_window}, cumulative {cumulative}");
        app.click("Context").await;
        assert!(bar_reads(&app, total, new_window).await, "CHAT-18, CHAT-3: {why}; expected the bar to show {total} of {new_window}; got {:?}", context_bar(&app).await);
        reading = (total, new_window);
    }
    assert!(eventually(async || compactions(home.path()).len() == 5 && compaction_settled(home.path(), 5)).await, "CHAT-18: clicked the context bar 5 times; expected 5 compactions; the fake recorded {:?}", compaction_events(home.path()));
    for event in compactions(home.path()) {
        assert_eq!(event["thread"], thread.as_str(), "CHAT-18: expected every compaction of the conversation's thread {thread}; got {event}");
    }
    kept("no-usage", "completed with no size of its own, after a measured one", reading).await;
    let typed = format!("{} {}", word(), word());
    let after = exchange(&app, home.path(), &typed).await;
    assert_eq!(after, thread, "CHAT-4, CHAT-18: after compactions of thread {thread}, some failed or refused; expected the next message {typed:?} to carry on it; it ran on {after}");
}

/// CHAT-4, CHAT-15, CHAT-5: below the threshold nothing compacts; at or above it, the next message waits,
/// showing Compacting, for the thread's compaction to complete, then runs once on the same thread.
#[tokio::test]
async fn codex_compacts_before_the_next_message_at_the_threshold_and_sends_it_once() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let threshold = between(30, 70, 40) as f64 / 100.0;
    let (app, _) = start_codex(home.path(), &model, &[("AUTO_COMPACT", &threshold.to_string())]).await;
    let window = between(150_000, 400_000, 41);
    let below = (window as f64 * (threshold - 0.15)) as u64;
    requests(home.path(), &[below], window);
    let thread = exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(compactions(home.path()).is_empty(),
        "CHAT-4, CHAT-15: used {below} of {window}, under the threshold {threshold}; expected no compaction before the next message; the fake recorded {:?}", compaction_events(home.path()));

    let above = (window as f64 * (threshold + 0.1)) as u64;
    requests(home.path(), &[above], window);
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert!(bar_reads(&app, above, window).await, "CHAT-3: used {above} of {window}; expected the bar to show it; got {:?}", context_bar(&app).await);

    std::fs::write(home.path().join("codex_compact"), "hold").unwrap();
    let (compacted, new_window) = (between(2_000, 9_000, 42), between(150_000, 400_000, 43));
    std::fs::write(home.path().join("codex_compact_usage"), format!("{compacted} {new_window} 999999")).unwrap();
    requests(home.path(), &[compacted + 500], new_window);
    let typed = format!("{} {}", word(), word());
    app.type_in_chat(&typed).await;
    let when = format!("used {above} of {window}, over the threshold {threshold}, then typed {typed:?}");
    assert!(eventually(async || compactions(home.path()).len() == 1).await, "CHAT-4, CHAT-15: {when}; expected a compaction first; the fake recorded {:?}", compaction_events(home.path()));
    assert_eq!(compactions(home.path())[0]["thread"], thread.as_str(), "CHAT-18: {when}; expected thread {thread} compacted");
    assert!(eventually(async || compacting(&app).await).await, "CHAT-5: {when}; compaction still running; expected Compacting; on screen: {:?}", app.on_screen().await);
    assert_eq!(runs_given(home.path(), &typed), 0, "CHAT-4: {when}; the compaction hasn't completed (Compacting shows); expected the message to wait for it, but codex exec already ran it");

    std::fs::write(home.path().join("compact_go"), "").unwrap();
    assert!(replied(&app, &typed).await, "CHAT-4: {when}; compaction completed; expected the message to run; on screen: {:?}", app.on_screen().await);
    assert_eq!(threads(home.path()).last(), Some(&thread), "CHAT-4: {when}; expected the message to carry on the compacted thread {thread}; threads: {:?}", threads(home.path()));
    assert!(eventually(async || !compacting(&app).await).await, "CHAT-5: the reply arrived; expected Compacting cleared; on screen: {:?}", app.on_screen().await);
    // A message after it, answered, so any second run of the first would have shown by then.
    std::fs::remove_file(home.path().join("codex_requests")).unwrap();
    std::fs::write(home.path().join("codex_usage"), "1000 0 0").unwrap();
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    assert_eq!(runs_given(home.path(), &typed), 1, "CHAT-4: {when}; expected the message sent once after compaction; codex exec ran it {} times", runs_given(home.path(), &typed));
    assert_eq!(compactions(home.path()).len(), 1, "CHAT-4: {when}, then a message under the threshold; expected one compaction; the fake recorded {:?}", compaction_events(home.path()));
}

/// CHAT-4, CHAT-15: compactions before a message that fail or are refused let each message proceed once, on
/// the same thread.
#[tokio::test]
async fn a_failed_codex_compaction_before_a_message_lets_it_proceed_once() {
    let home = tempfile::tempdir().unwrap();
    let model = format!("gpt-{}", word());
    let (app, _) = start_codex(home.path(), &model, &[("AUTO_COMPACT", "0.5")]).await;
    let window = between(150_000, 400_000, 50);
    let above = (window as f64 * 0.8) as u64;
    requests(home.path(), &[above], window);
    let thread = exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    let mut sent = Vec::new();
    for (n, mode, how) in [(1, "fail", "its turn failed"), (2, "reject", "it was refused")] {
        std::fs::write(home.path().join("codex_compact"), mode).unwrap();
        let typed = format!("{} {}", word(), word());
        let when = format!("used {above} of {window}, over the threshold 0.5, typed {typed:?}, and the compaction before it failed ({how})");
        let on = exchange(&app, home.path(), &typed).await;
        assert_eq!(compactions(home.path()).len(), n, "CHAT-4, CHAT-15: {when}; expected one compaction tried before it; the fake recorded {:?}", compaction_events(home.path()));
        assert_eq!(on, thread, "CHAT-4: {when}; expected the session intact, the message on thread {thread}; it ran on {on}");
        sent.push((typed, when));
    }
    // Each was answered before the next was typed, and one more follows, so any second run has shown by then.
    std::fs::write(home.path().join("codex_compact"), "").unwrap();
    exchange(&app, home.path(), &format!("{} {}", word(), word())).await;
    for (typed, when) in sent {
        assert_eq!(runs_given(home.path(), &typed), 1, "CHAT-4: {when}; expected the message run once; codex exec ran it {} times", runs_given(home.path(), &typed));
    }
}
