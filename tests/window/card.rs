use super::*;

/// DOT-4, DOT-7
#[tokio::test]
async fn dot_snaps_and_card_opens_and_closes_whole() {
    let app = App::start("claude", &[], &[]).await;
    assert!(eventually(async || dot(&app).is_some()).await, "DOT-4: expected a dot to open the card; saw {:?}", windows(&app));
    let mut cmd = std::process::Command::new("python3");
    app.apply_display_env(&mut cmd);
    let out = cmd.arg(support("card.py")).arg(app.pid().to_string()).arg(id(&dot(&app).unwrap())).output().unwrap();
    let frames: Vec<Vec<i64>> = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("DOT-4, DOT-7: could not observe dot and card: {}", String::from_utf8_lossy(&out.stderr)));
    assert!(frames.len() == 1 && frames[0][4] == 255 && frames[0][6] == u32::MAX as i64,
        "DOT-4: clicked dot then Close; expected constant place, size and painted width, full alpha 255 and opacity 4294967295 from first paint through the last before disappearance; [x,y,w,h,alpha,painted width,opacity] changed as follows: {frames:?}");
}

async fn close(app: &App) {
    app.click("Close").await;
    assert!(eventually(async || !shows(app, "Pop out").await).await, "DOT-5: clicked Close; still shows Pop out");
}

async fn position(app: &App) -> Value {
    let read = ask(app, &["scroll", "Answer"]).await;
    serde_json::from_str(&read).unwrap_or_else(|_| panic!("DOT-5: expected conversation scroll position, got {read:?}"))
}

/// DOT-5
#[tokio::test]
async fn reopen_immediately_at_latest_with_section_and_draft() {
    reopen_after_scrolling_up(Duration::ZERO).await;
}

/// DOT-5
#[tokio::test]
async fn reopen_after_idle_at_latest_with_section_and_draft() {
    reopen_after_scrolling_up(Duration::from_secs(12)).await;
}

async fn reopen_after_scrolling_up(delay: Duration) {
    let (app, last) = open(30).await;
    app.click("Tasks").await;
    assert!(eventually(async || rail::marked_active(&app, "Tasks").await).await, "DOT-5: opened Tasks; not marked active");
    let draft = word();
    assert!(desktop(app.pid(), &["type", &draft]).await.status.success(), "DOT-5: couldn't type {draft}");
    let initial = position(&app).await;
    ask(&app, &["scroll", "Answer", &format!("0.{}", number(25, 65))]).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = position(&app).await;
    let at = before["at"].as_f64().unwrap();
    let bottom = before["max"].as_f64().unwrap() - before["page"].as_f64().unwrap();
    assert!(initial["at"].as_f64().unwrap() - at > 10.0 && at > 10.0 && bottom - at > 10.0,
        "DOT-5: tried to scroll into the middle before closing; expected movement away from the bottom, got {initial} then {before}");
    close(&app).await;
    let closed = tokio::time::Instant::now();
    if !delay.is_zero() { tokio::time::sleep(delay).await; }
    app.click_dot().await;
    let elapsed = closed.elapsed();
    assert!(!delay.is_zero() || elapsed < Duration::from_secs(1),
        "DOT-5 setup: expected to click the dot within one second of closing, took {elapsed:?}");
    assert!(eventually(async || rail::marked_active(&app, "Tasks").await && app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "DOT-5: reopened after {elapsed:?}; expected Tasks and conversation ending {last}; saw {:?}", app.on_screen().await);
    assert_eq!(ask(&app, &["field"]).await, draft, "DOT-5: reopened after {elapsed:?}; expected unsent draft {draft}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = position(&app).await;
    let bottom = after["max"].as_f64().unwrap() - after["page"].as_f64().unwrap();
    assert!(after["at"].as_f64().unwrap() >= bottom - 3.0,
        "DOT-5: scrolled up to {before}, reopened after {elapsed:?}; expected latest message at bottom {bottom}, got {after}");
}

/// DOT-5
#[tokio::test]
async fn reopen_at_latest_includes_new_messages() {
    let session = format!("conversation-{}", word());
    let (history, last) = conversation(&session, 30);
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "DOT-5: opened {session}; expected last reply ending {last}; saw {:?}", app.on_screen().await);
    ask(&app, &["scroll", "Answer", "1"]).await;
    close(&app).await;
    let marker = word();
    let started = app.cli(&["watches", "start", &format!("echo {marker}")], &[("SAAMBHA_CONVERSATION", &session)], None);
    assert!(started.status.success(), "DOT-5: expected watch in {session} to start, got {started:?}");
    assert!(eventually(async || app.history().iter().any(|call| call.to_string().contains(&marker))).await,
        "DOT-5: expected watch output {marker} delivered to {session}, saw {:?}", app.agent_calls());
    assert!(eventually(async || app.descriptions().await.iter().any(|s| s == "Ready")).await,
        "DOT-5: waited for reply to {marker}, dot never returned to Ready");
    app.click_dot().await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&marker))).await,
        "DOT-5: reopened {session}; expected new watch message containing {marker}, saw {:?}", app.on_screen().await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let scroll = position(&app).await;
    let bottom = scroll["max"].as_f64().unwrap() - scroll["page"].as_f64().unwrap();
    assert!(scroll["at"].as_f64().unwrap() >= bottom - 3.0,
        "DOT-5: left at latest, received {marker} while closed; expected bottom {bottom}, got {scroll}");
}

/// DOT-5, CHAT-17, CHAT-32
#[tokio::test]
async fn reopening_keeps_an_unsent_picture() {
    let (app, _) = open(1).await;
    let random_colour = || format!("{:02x}{:02x}{:02x}", number(180, 250), number(10, 80), number(100, 170));
    let colour = random_colour();
    let check = |action: &str, colour: &str| {
        let mut cmd = std::process::Command::new("python3");
        app.apply_display_env(&mut cmd);
        cmd.arg(support("attachment.py")).arg(app.pid().to_string()).args([action, colour]).output().unwrap()
    };
    let picture = |action: &str| check(action, &colour);
    let paste = picture("paste");
    assert!(paste.status.success(), "DOT-5: couldn't paste picture #{colour}: {}", String::from_utf8_lossy(&paste.stderr));
    let visible = async || picture("visible").status.success();
    assert!(eventually(visible).await,
        "DOT-5 setup: pasted picture #{colour}; no matching thumbnail before closing; saw {:?}", app.on_screen().await);
    close(&app).await;
    tokio::time::sleep(Duration::from_secs(12)).await;
    app.click_dot().await;
    assert!(eventually(visible).await,
        "DOT-5: left picture #{colour} attached without sending, reopened after 12s; expected same thumbnail, got {:?}; saw {:?}",
        picture("visible"), app.on_screen().await);

    for (i, text) in [word(), String::new()].iter().enumerate() {
        let colour = if i == 0 { colour.clone() } else { random_colour() };
        let picture = |action: &str| check(action, &colour);
        let case = format!("CHAT-32: pasted #{colour} and sent {text:?}");
        assert!((i == 0 || picture("paste").status.success()) && eventually(async || {
            let Some([_, y, _, _]) = bounds(&app, "field-bounds").await else { return false };
            picture(&format!("above:{y}")).status.success()
        }).await, "{case}: expected a thumbnail above the field before sending, saw {:?}", app.on_screen().await);
        app.type_in_chat(text).await;
        let calls = || app.file("agent/claude_calls.jsonl");
        assert!(eventually(async || calls().lines().count() > i).await,
            "{case}: expected Claude to run, got {}", calls());
        let call: Value = serde_json::from_str(calls().lines().nth(i).unwrap()).unwrap();
        let input = call["input"].as_str().unwrap_or_default();
        let path = input.split_whitespace().map(|s| s.trim_matches(['[', ']', ',', '"']))
            .find(|s| Path::new(s).is_absolute() && Path::new(s).is_file()).unwrap_or_default();
        assert!(input.contains(text) && !path.is_empty() && picture(path).status.success(),
            "{case}: expected command with a readable file matching #{colour}, got {input:?}");
        assert!(eventually(async || picture("visible").status.code() == Some(1)).await, "CHAT-17, {case}: expected thumbnail cleared, got {:?}", picture("visible"));
    }

    let colour = random_colour();
    let picture = |action: &str| check(action, &colour);
    assert!(picture("paste").status.success() && eventually(async || picture("visible").status.success()).await,
        "CHAT-32: pasted #{colour} to remove it; expected thumbnail, saw {:?}", app.on_screen().await);
    let cleared = async || picture("visible").status.code() == Some(1);
    assert!(app.on_screen().await.iter().any(|s| s == "Remove"),
        "CHAT-32: expected Remove for #{colour}, saw {:?}", app.on_screen().await);
    app.click("×").await;
    assert!(eventually(cleared).await, "CHAT-32: clicked Remove for #{colour}; thumbnail still present: {:?}", picture("visible"));
}

fn randr(app: &App, args: &[&str]) {
    let mut cmd = std::process::Command::new("python3");
    app.apply_display_env(&mut cmd);
    let out = cmd.arg(support("resize.py")).args(args).output().unwrap();
    assert!(out.status.success(), "DOT-6: RandR {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
}

// The display can be leased again even after an assertion fails.
struct Restore<'a>(&'a App, String);

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let mut cmd = std::process::Command::new("python3");
        self.0.apply_display_env(&mut cmd);
        let _ = cmd.arg(support("resize.py")).arg(&self.1).status();
    }
}

fn keyboard(app: &App) -> std::process::Child {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut cmd = std::process::Command::new("python3");
    app.apply_display_env(&mut cmd);
    let mut child = cmd.arg(support("keyboard.py")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut ready = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "focused", "DOT-6: other window didn't get keyboard focus");
    child
}

async fn bounds(app: &App, command: &str) -> Option<[i64; 4]> {
    let [left, top, _, _] = place(&windows(app).into_iter().find(|w| dock(w) && place(w)[2] > DOT)?);
    let [x, y, w, h] = serde_json::from_str::<[i64; 4]>(&ask(app, &[command]).await).ok()?;
    Some([left + x, top + y, w, h])
}

async fn check_card(app: &App, size: [i64; 2], dot: [i64; 4], case: &str) {
    let [dx, dy, dw, dh] = dot;
    let beside = |[x, y, w, h]: [i64; 4]| {
        let gap_x = (dx - x - w).max(x - dx - dw);
        let gap_y = (dy - y - h).max(y - dy - dh);
        w > 0 && h > 0 && x >= 0 && y >= 0 && x + w <= size[0] && y + h <= size[1]
            && (gap_x >= 0 || gap_y >= 0)
            && gap_x.max(0).pow(2) + gap_y.max(0).pow(2) <= dw.pow(2)
    };
    assert!(eventually(async || bounds(app, "card-bounds").await.is_some_and(beside)).await,
        "{case}: expected open card wholly on {size:?} clear of dot {dot:?} and within {dw}px of it, got {:?}", bounds(app, "card-bounds").await);
}

/// DOT-6, WIN-2, WIN-3
#[tokio::test]
async fn resize_screen() {
    let (app, _) = open(1).await;
    let original = screen(&app);
    let restore = Restore(&app, format!("{}x{}", original[0], original[1]));
    let small = String::from("1024x768");
    let initial = dot(&app).unwrap_or_else(|| panic!("DOT-6: expected initial dot, got {:?}", windows(&app)));
    let [left, top, width, height] = place(&initial);
    assert_eq!([left, top], [original[0]-width-8, original[1]-height-8], "DOT-6: expected default dot 8 px from both bottom right edges on {original:?}, got {initial}");
    check_card(&app, original, place(&initial), "DOT-6: before resize").await;

    let mut focus_losses = Vec::new();
    for state in ["closed", "open", "window", "dragged"] {
        let dx = -number(100, 175);
        let dy = -number(300, 390);
        if state == "dragged" {
            close(&app).await;
            let out = x(&app, &["drag", &id(&dot(&app).unwrap()), &(width/2).to_string(), &(height/2).to_string(), &dx.to_string(), &dy.to_string()]);
            let dropped = [left + dx, top + dy, width, height];
            assert!(out.status.success() && eventually(async || dot(&app).is_some_and(|w| place(&w) == dropped)).await,
                "DOT-6: dragged by {dx},{dy}; expected dot at {dropped:?}, got {:?}", dot(&app));
        }
        for (mode, size) in [(&small, [1024, 768]), (&restore.1, original)] {
            let case = format!("DOT-6: resized to {size:?} with chat {state}");
            let mut window = None;
            let mut other = None;
            match state {
                "closed" => close(&app).await,
                "window" => window = Some(pop_out(&app).await),
                "open" => other = Some(keyboard(&app)),
                _ if size == original => close(&app).await,
                _ => (),
            }
            randr(&app, &[mode]);
            assert_eq!(screen(&app), size, "{case}: Xvfb did not resize");
            if let Some(w) = window {
                tokio::time::sleep(Duration::from_millis(500)).await;
                assert!(dot(&app).is_none(), "{case}: WIN-3 expected hidden dot, saw {:?}", dot(&app));
                x(&app, &["close", &id(&w)]);
            }
            let wanted = if state == "dragged" {
                [(left + dx).min(size[0]-width), (top + dy).min(size[1]-height), width, height]
            } else {
                [size[0]-width-8, size[1]-height-8, width, height]
            };
            assert!(eventually(async || dot(&app).is_some_and(|w| place(&w) == wanted)).await,
                "{case}: expected dot at {wanted:?}, got {:?}", dot(&app));
            if let Some(child) = other {
                check_card(&app, size, wanted, &case).await;
                tokio::time::sleep(Duration::from_secs(1)).await;
                let out = child.wait_with_output().unwrap();
                if !out.status.success() {
                    let loss = format!("{case}: expected keyboard to stay with other window: {}", String::from_utf8_lossy(&out.stderr));
                    eprintln!("{loss}");
                    focus_losses.push(loss);
                }
                close(&app).await;
            }
            let click = desktop(app.pid(), &["dot"]).await;
            assert!(click.status.success(), "{case}: could not click dot: {click:?}");
            check_card(&app, size, wanted, &format!("{case}, clicked dot")).await;
            tokio::time::sleep(Duration::from_secs(4)).await;
            check_card(&app, size, wanted, &format!("{case}, four seconds after click")).await;
        }
    }
    assert!(focus_losses.is_empty(), "{}", focus_losses.join("\n"));
}

fn accessibility_reader(app: &App) -> std::process::Child {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut cmd = std::process::Command::new("python3");
    app.apply_display_env(&mut cmd);
    let mut reader = cmd.arg(support("reader.py")).arg(app.pid().to_string())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut ready = String::new();
    BufReader::new(reader.stdout.take().unwrap()).read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ready", "DOT-5: accessibility reader failed to start");
    reader
}

/// DOT-5
#[tokio::test]
async fn reopen_while_reading_accessibility_tree() {
    let (app, _) = open(1).await;
    let reader = accessibility_reader(&app);
    for cycle in 1..=30 {
        close(&app).await;
        app.click_dot().await;
        assert!(eventually(async || shows(&app, "Pop out").await).await,
            "DOT-5: Close then dot while reading windows, cycle {cycle}: expected live card, saw {:?}", app.on_screen().await);
    }
    assert!(reader.wait_with_output().unwrap().status.success(), "DOT-5: accessibility reader failed during reopen");
    assert!(shows(&app, "Pop out").await, "DOT-5: expected live card after 30 reopens during accessibility reads");
}

/// DOT-6
#[tokio::test]
async fn clicking_card_field_reclaims_keyboard() {
    use std::io::Write;
    let (app, _) = open(1).await;
    let mut other = keyboard(&app);
    let [x, y, w, h] = bounds(&app, "field-bounds").await
        .unwrap_or_else(|| panic!("DOT-6: expected open card's text field, saw {:?}", windows(&app)));
    assert!(w > 0 && h > 0, "DOT-6: expected clickable field, got {w}x{h}");
    let (x, y) = (x + w / 2, y + h / 2);
    let text = word();
    writeln!(other.stdin.take().unwrap(), "{x} {y} {text}").unwrap();
    let out = other.wait_with_output().unwrap();
    let typed = eventually(async || ask(&app, &["field"]).await == text).await;
    assert!(typed && out.status.success(),
        "DOT-6: with another window focused, clicked field at ({x},{y}) and typed {text:?} through X; expected it only in the card, got {:?} in card; keyboard probe {}: {}",
        ask(&app, &["field"]).await, out.status, String::from_utf8_lossy(&out.stderr));
}

/// DOT-5, WIN-2, CHAT-10
#[tokio::test]
async fn changing_windows_while_reading_accessibility_tree() {
    let (app, _) = open(1).await;
    let reader = accessibility_reader(&app);
    let logs = || windows(&app).into_iter().find(|w| w["title"] == "Saambha logs");
    for round in 1..=10 {
        let step = |action: &str| eprintln!("DOT-5, WIN-2: accessibility reader round {round}: {action}");
        step("Pop out");
        pop_out(&app).await;
        step("Back to the card");
        app.click("Back to the card").await;
        assert!(eventually(async || shows(&app, "Pop out").await).await,
            "WIN-2: round {round}, expected card after Back to the card, saw {:?}", app.on_screen().await);
        step("Pop out again");
        let chat = pop_out(&app).await;
        step("close chat from title bar");
        x(&app, &["close", &id(&chat)]);
        assert!(eventually(async || chat_window(&app).is_none() && dot(&app).is_some()).await,
            "WIN-2: round {round}, expected dot instead of chat window after title-bar close, saw {:?}", windows(&app));
        step("click dot after title-bar close");
        app.click_dot().await;

        for hide in [false, true] {
            step("open Logs from rail");
            app.click("Logs").await;
            assert!(eventually(async || logs().is_some()).await,
                "CHAT-10: round {round}, expected Saambha logs after clicking Logs, saw {:?}", windows(&app));
            if hide {
                step("close card with Logs open");
                close(&app).await;
            }
            step(if hide { "close Logs after card" } else { "close Logs before card" });
            let log = logs().unwrap_or_else(|| panic!("CHAT-10: round {round}, Logs vanished before close, saw {:?}", windows(&app)));
            x(&app, &["close", &id(&log)]);
            assert!(eventually(async || logs().is_none()).await,
                "DOT-5, CHAT-10: round {round}, expected Logs gone after close, saw {:?}", windows(&app));
        }
        step("reopen card after closing Logs");
        app.click_dot().await;
        assert!(eventually(async || shows(&app, "Pop out").await).await,
            "DOT-5: round {round}, expected live card after clicking dot, saw {:?}", app.on_screen().await);
    }
    assert!(reader.wait_with_output().unwrap().status.success(), "DOT-5, WIN-2: reader failed during window changes");
    assert!(app.device(HERE).get("/status").await.0.is_success(), "DOT-5, WIN-2: no response after 10 rounds of window changes");
}
