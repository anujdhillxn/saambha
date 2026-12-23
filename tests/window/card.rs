use super::*;

/// DOT-4
#[tokio::test]
async fn card_opens_and_closes_whole() {
    let app = App::start("claude", &[], &[]).await;
    assert!(eventually(async || dot(&app).is_some()).await, "DOT-4: expected a dot to open the card; saw {:?}", windows(&app));
    let mut cmd = std::process::Command::new("python3");
    app.apply_display_env(&mut cmd);
    let out = cmd.arg(support("card.py")).arg(app.pid().to_string()).arg(id(&dot(&app).unwrap())).output().unwrap();
    let frames: Vec<Vec<i64>> = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("DOT-4: could not observe opening and closing: {}", String::from_utf8_lossy(&out.stderr)));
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
    let started = app.cli(&["watch", &format!("echo {marker}")], &[("SAAMBHA_CONVERSATION", &session)], None);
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

/// DOT-5
#[tokio::test]
async fn reopening_keeps_an_unsent_picture() {
    let (app, _) = open(1).await;
    let colour = format!("{:02x}{:02x}{:02x}", number(180, 250), number(10, 80), number(100, 170));
    let picture = |action: &str| {
        let mut cmd = std::process::Command::new("python3");
        app.apply_display_env(&mut cmd);
        cmd.arg(support("attachment.py")).arg(app.pid().to_string()).args([action, &colour]).output().unwrap()
    };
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
}

/// DOT-6
#[tokio::test]
async fn resize_screen_card_closed() {
    resize("closed").await;
}

/// DOT-6
#[tokio::test]
async fn resize_screen_card_open() {
    resize("open").await;
}

/// DOT-6, WIN-2, WIN-3
#[tokio::test]
async fn resize_screen_chat_window() {
    resize("window").await;
}

fn randr(app: &App, args: &[&str]) {
    let mut cmd = std::process::Command::new("xrandr");
    app.apply_display_env(&mut cmd);
    let out = cmd.args(args).output().unwrap();
    assert!(out.status.success(), "DOT-6: xrandr {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
}

// The display can be leased again even after an assertion fails.
struct Restore<'a>(&'a App, String);

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let mut cmd = std::process::Command::new("xrandr");
        self.0.apply_display_env(&mut cmd);
        let _ = cmd.args(["--output", "screen", "--mode", &self.1]).status();
    }
}

async fn resize(state: &str) {
    let (app, _) = open(1).await;
    let original = screen(&app);
    let restore = Restore(&app, format!("{}x{}", original[0], original[1]));
    let small = format!("small-{}", word());
    randr(&app, &["--newmode", &small, "65", "1024", "1048", "1184", "1344", "768", "771", "777", "806"]);
    randr(&app, &["--addmode", "screen", &small]);
    let card = || windows(&app).into_iter().find(|w| dock(w) && place(w)[2] > DOT);
    let [left, top, width, height] = dot(&app).map(|w| place(&w))
        .unwrap_or_else(|| panic!("DOT-6: expected initial dot, got {:?}", windows(&app)));
    let initial_card = card().map(|w| place(&w));
    for (mode, size) in [(&small, [1024, 768]), (&restore.1, original)] {
        let case = format!("DOT-6: resized to {size:?} with chat {state}");
        let window = match state {
            "closed" => { close(&app).await; None }
            "window" => Some(pop_out(&app).await),
            _ => None,
        };
        randr(&app, &["--output", "screen", "--mode", mode]);
        assert_eq!(screen(&app), size, "{case}: Xvfb did not resize");
        let inside = |w: &Value| {
            let [x, y, width, height] = place(w);
            x >= 0 && y >= 0 && x + width <= size[0] && y + height <= size[1]
        };
        // Preserve the default dot's offsets from the right and bottom edges.
        let wanted = [left + size[0] - original[0], top + size[1] - original[1], width, height];
        let placed = || dot(&app).is_some_and(|w| inside(&w) && place(&w) == wanted);
        let visible = || card().is_some_and(|w| inside(&w) && (size != original || Some(place(&w)) == initial_card));
        if let Some(w) = window {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(dot(&app).is_none(), "{case}: WIN-3 expected hidden dot, saw {:?}", dot(&app));
            x(&app, &["close", &id(&w)]);
        }
        assert!(eventually(async || placed()).await, "{case}: expected dot wholly on screen at {wanted:?}, got {:?}", windows(&app));
        if state == "open" {
            assert!(eventually(async || visible()).await, "{case}: expected open card wholly on screen, got {:?}", windows(&app));
            close(&app).await;
        }
        let click = desktop(app.pid(), &["dot"]).await;
        assert!(click.status.success(), "{case}: could not click dot: {click:?}");
        assert!(eventually(async || visible() && shows(&app, "Pop out").await).await,
            "{case}: clicked dot; expected card wholly on screen (original place {initial_card:?} on return), got {:?}", windows(&app));
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(visible() && shows(&app, "Pop out").await, "{case}: four seconds after click expected card still open wholly on screen, got {:?}", windows(&app));
    }
}
