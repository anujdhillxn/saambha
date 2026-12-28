use super::*;

/// WIN-1
#[tokio::test]
async fn pop_out_moves_the_chat_into_an_ordinary_window() {
    let (app, last) = open(30).await;

    let header = ask(&app, &["buttons", "Pop out"]).await;
    let header: Vec<&str> = header.lines().collect();
    let at = |name: &str| header.iter().position(|b| *b == name);
    assert!(matches!((at("Pop out"), at("Close")), (Some(p), Some(c)) if c == p + 1),
        "WIN-1: expected the chat header's Pop out button just left of its Close button; the header's buttons, in order: {header:?}");
    assert!(at("Menu").is_none() && !app.on_screen().await.iter().any(|s| s == "Menu"),
        "CHAT-6: expected no menu button in the chat's header; the header's buttons, in order: {header:?}");

    let typed = format!("{} {} {}", word(), word(), word());
    assert!(desktop(app.pid(), &["type", &typed]).await.status.success(), "WIN-1: expected the chat's command field to take typing; on screen: {:?}", app.on_screen().await);
    let scroll = |to: Option<f64>| {
        let mut args = vec!["scroll".to_string(), "Answer".to_string()];
        args.extend(to.map(|f| f.to_string()));
        let app = &app;
        async move { serde_json::from_str::<Value>(&ask(app, &args.iter().map(String::as_str).collect::<Vec<_>>()).await).ok() }
    };
    let fraction = |s: &Value| s["at"].as_f64().unwrap() / (s["max"].as_f64().unwrap() - s["page"].as_f64().unwrap()).max(1.0);
    let wanted = number(25, 60) as f64 / 100.0;
    scroll(Some(wanted)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = scroll(None).await.expect("WIN-1: expected the conversation to scroll in the card");

    let window = pop_out(&app).await;

    assert_eq!(window["title"], "Saambha", "WIN-1: clicked Pop out; expected the window titled Saambha; it's titled {}", window["title"]);
    assert_eq!(window["icon"], true, "WIN-1: clicked Pop out; expected the window to have the app's icon (_NET_WM_ICON); it has none: {window}");
    assert_eq!(window["skip_taskbar"], false, "WIN-1: clicked Pop out; expected the window in Alt+Tab and the dock; it asks to be left out of the taskbar: {window}");
    assert!(window["type"].as_array().unwrap().iter().all(|t| t == "_NET_WM_WINDOW_TYPE_NORMAL"),
        "WIN-1: clicked Pop out; expected an ordinary window (with a title bar, in Alt+Tab and the dock); its window type is {}", window["type"]);
    assert_eq!(window["fixed"], false, "WIN-1: clicked Pop out; expected a window that can be resized; its size hints fix its size: {window}");

    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "WIN-1: clicked Pop out on a conversation whose last reply ends \"{last}\"; expected the window on that conversation; on screen: {:?}", app.on_screen().await);
    let field = ask(&app, &["field"]).await;
    assert_eq!(field, typed, "WIN-1: typed \"{typed}\" in the card's command field without sending it, then clicked Pop out; expected the window's command field to hold it; it holds \"{field}\"");
    let after = scroll(None).await.expect("WIN-1: expected the conversation in the window, in a scrolled pane");
    // The same place: the same offset, or (as the window's width rewraps the text) the same share of the
    // way down. A share alone misleads when the conversation scrolls only a little: a few pixels are many percent.
    let offset = |s: &Value| s["at"].as_f64().unwrap();
    let same_offset = (offset(&after) - offset(&before)).abs() <= 0.2 * before["page"].as_f64().unwrap();
    assert!(same_offset || (fraction(&after) - fraction(&before)).abs() <= 0.2,
        "WIN-1: scrolled the conversation {:.0}% of the way down in the card (at {} of {} px), then clicked Pop out; expected the window at the same place in it; it's {:.0}% of the way down (at {} of {} px)",
        fraction(&before) * 100.0, before["at"], before["max"], fraction(&after) * 100.0, after["at"], after["max"]);

    x(&app, &["maximize", &id(&window)]);
    let [width, height] = screen(&app);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true && place(&w)[2..] == [width, height])).await,
        "WIN-1: asked the window manager to maximize the chat's window, as its title bar's button does; expected it to fill the {width}x{height} screen; it's {}", json!(chat_window(&app)));
}

/// WIN-2, WIN-3
#[tokio::test]
async fn back_to_the_card_or_closing_the_window_brings_the_dot_back() {
    let (app, _) = open(3).await;
    let was = dot(&app).unwrap_or_else(|| panic!("WIN-2: expected the dot on screen before popping the chat out; the app's windows: {}", json!(windows(&app))));
    assert_eq!(count(&app, "Close").await, 1, "WIN-2: expected the card's Close button on screen before popping out; on screen: {:?}", app.on_screen().await);

    pop_out(&app).await;
    assert!(eventually(async || dot(&app).is_none()).await, "WIN-3: clicked Pop out; expected the dot hidden while the chat is in the window; it's on screen: {}", json!(dot(&app)));
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(dot(&app).is_none(), "WIN-3: clicked Pop out; expected the dot to stay hidden while the chat is in the window; it came back: {}", json!(dot(&app)));
        let (send, pop, back, close) = (count(&app, "Send").await, count(&app, "Pop out").await, count(&app, "Back to the card").await, count(&app, "Close").await);
        assert_eq!((send, pop, back, close), (1, 0, 1, 0),
            "WIN-2, WIN-3: clicked Pop out; expected the chat in one place only, the window: one Send button, no Pop out button, one Back to the card button, no card Close button; found {send}, {pop}, {back} and {close}; on screen: {:?}", app.on_screen().await);
    }

    app.click("Back to the card").await;
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: clicked Back to the card; expected the chat's window gone; it's still on screen: {}", json!(chat_window(&app)));
    assert!(eventually(async || shows(&app, "Pop out").await && shows(&app, "Send").await && shows(&app, "Close").await).await,
        "WIN-2: clicked Back to the card; expected the chat shown in its card (its Pop out, Send and Close buttons on screen); on screen: {:?}", app.on_screen().await);
    assert!(eventually(async || dot(&app).is_some_and(|d| place(&d) == place(&was))).await,
        "WIN-2: clicked Back to the card; expected the dot back where it was, {}; it's {}", json!(place(&was)), json!(dot(&app)));

    let window = pop_out(&app).await;
    x(&app, &["close", &id(&window)]);
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: closed the chat's window from its title bar (WM_DELETE_WINDOW); expected it gone; it's still on screen: {}", json!(chat_window(&app)));
    assert!(eventually(async || dot(&app).is_some_and(|d| place(&d) == place(&was))).await,
        "WIN-2: closed the chat's window from its title bar; expected the dot back where it was, {}; it's {}", json!(place(&was)), json!(dot(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (send, pop) = (count(&app, "Send").await, count(&app, "Pop out").await);
    assert_eq!((send, pop), (0, 0), "WIN-2: closed the chat's window from its title bar; expected the chat back in its card, which stays hidden (no Send or Pop out button on screen); found {send} Send and {pop} Pop out; on screen: {:?}", app.on_screen().await);
    assert!(app.device(HERE).get("/status").await.0.is_success(), "WIN-2: closed the chat's window from its title bar; expected Saambha still running; it no longer answers");
}

/// WIN-4
#[tokio::test]
async fn the_window_keeps_its_place_and_the_chat_stays_in_it() {
    let (app, _) = open(3).await;
    let log = app.wm_log();
    let window = pop_out(&app).await;
    let [across, down] = screen(&app); // a place on any screen, fully on it, smaller than it
    let (width, height) = (number(across / 2, across * 3 / 4), number(down / 2, down * 3 / 4));
    let wanted = [number(0, across - width), number(0, down - height), width, height];
    let wanted_args = wanted.map(|n| n.to_string());
    let window_id = id(&window);
    let mut args = vec!["move", window_id.as_str()];
    args.extend(wanted_args.iter().map(String::as_str));
    x(&app, &args);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| place(&w) == wanted)).await,
        "WIN-4: moved and resized the chat's window to {} (x, y, width, height); it's {}", json!(wanted), json!(chat_window(&app)));
    tokio::time::sleep(Duration::from_millis(500)).await;

    app.click("Back to the card").await;
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: clicked Back to the card; expected the chat's window gone; it's {}", json!(chat_window(&app)));
    pop_out(&app).await;
    assert!(eventually(async || chat_window(&app).is_some_and(|w| place(&w) == wanted)).await,
        "WIN-4: moved and resized the chat's window to {}, went back to the card and popped out again; expected the window there again; it's {}", json!(wanted), json!(chat_window(&app)));

    let app = app.restart(&[]).await;
    let pid = app.pid();
    assert!(eventually(async || chat_window(&app).is_some()).await,
        "WIN-4: quit Saambha with the chat in its window, and started it again; expected it to start with the chat in the window; the app's windows: {}", json!(windows(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(place(&chat_window(&app).unwrap()), wanted,
        "WIN-4: quit Saambha with the chat's window at {} (x, y, width, height), and started it again; expected the window there; it's {}", json!(wanted), json!(chat_window(&app)));
    assert!(dot(&app).is_none(), "WIN-4: started Saambha again with the chat left in its window; expected the dot hidden; it's on screen: {}", json!(dot(&app)));
    if let Some(log) = &log {
        let shown: Vec<Value> = std::fs::read_to_string(log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|w| w["pid"] == pid && dock(w) && w["width"].as_i64().unwrap() <= DOT && w["height"].as_i64().unwrap() <= DOT).collect();
        assert!(shown.is_empty(), "WIN-4: started Saambha again with the chat left in its window; expected the dot hidden from the start; it came on screen: {}", json!(shown));
    }

    let window = chat_window(&app).unwrap();
    x(&app, &["maximize", &id(&window)]);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true)).await,
        "WIN-4: maximized the chat's window from its title bar; expected it maximized; it's {}", json!(chat_window(&app)));
    tokio::time::sleep(Duration::from_millis(500)).await;
    app.click("Back to the card").await;
    assert!(eventually(async || chat_window(&app).is_none()).await, "WIN-2: clicked Back to the card; expected the chat's window gone; it's {}", json!(chat_window(&app)));
    app.click("Pop out").await;
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true)).await,
        "WIN-4: maximized the chat's window, went back to the card and popped out again; expected the window maximized again; it's {}", json!(chat_window(&app)));
    let app = app.restart(&[]).await;
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true)).await,
        "WIN-4: quit Saambha with the chat's window maximized, and started it again; expected the window maximized; the app's windows: {}", json!(windows(&app)));
}

/// WIN-5
#[tokio::test]
async fn in_a_wide_window_the_conversation_stays_readable_and_works() {
    let (app, _) = open(12).await;
    let window = pop_out(&app).await;
    let [width, height] = screen(&app);
    let wide = [0, 0, width - number(0, 20), height - number(40, 100)];
    let wide_args = wide.map(|n| n.to_string());
    let window_id = id(&window);
    let mut args = vec!["move", window_id.as_str()];
    args.extend(wide_args.iter().map(String::as_str));
    x(&app, &args);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| place(&w)[2..] == wide[2..])).await,
        "WIN-5: resized the chat's window to {}x{}; it's {}", wide[2], wide[3], json!(chat_window(&app)));

    assert!(shows(&app, "New conversation").await, "WIN-5: expected the sidebar (its New conversation button) in the window as in the card; on screen: {:?}", app.on_screen().await);
    let command = format!("{} {}", word(), word());
    assert!(desktop(app.pid(), &["type", &command]).await.status.success(), "WIN-5: expected the window's command field to take typing; on screen: {:?}", app.on_screen().await);
    app.click("Send").await;
    // The fake agent echoes its whole prompt, which may carry the conversation so far before the command.
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.starts_with("You said: ") && s.ends_with(&command))).await,
        "WIN-5: typed \"{command}\" in the window's command field and clicked Send; expected the agent's reply (the fake's \"You said: ...{command}\") in the conversation, as in the card; on screen: {:?}", app.on_screen().await);

    app.click(&sidebar_toggle(&app, "window").await).await; // so only the conversation spans the window
    tokio::time::sleep(Duration::from_secs(1)).await;
    // The conversation's column: from the leftmost thing it shows (a reply, a time) to the rightmost (what
    // was said), as laid out in the window. Not any one message: replies sit left in it, what was said right.
    let shown = app.on_screen().await;
    let column: Value = serde_json::from_str(&ask(&app, &["column", "You said: "]).await)
        .unwrap_or_else(|_| panic!("WIN-5: expected the conversation on screen in the window; on screen: {shown:?}"));
    let (left, right, across) = (column["left"].as_i64().unwrap(), column["right"].as_i64().unwrap(), column["window"].as_i64().unwrap());
    let (used, margins) = (right - left, [left, across - right]);
    assert!(used <= 940, "WIN-5: in a window {across} px wide, with the sidebar hidden, expected the conversation at most about 900 px wide; what it shows spans {used} px (x {left} to {right})");
    assert!((margins[0] - margins[1]).abs() <= 48, "WIN-5: in a window {across} px wide, with the sidebar hidden, expected the conversation centred; what it shows spans x {left} to {right}, {} px from the left and {} px from the right", margins[0], margins[1]);
}

/// WIN-6
#[tokio::test]
async fn the_window_header_shows_what_the_dot_would() {
    let (app, _) = open(3).await;
    pop_out(&app).await;
    let hotkey = app.device(HERE);
    let state = |what: &'static str| {
        let app = &app;
        async move {
            let tree = ask(app, &["tree"]).await;
            let dot_shows = tree.lines().any(|line| {
                let mut cols = line.split('\t');
                let role = cols.next().unwrap_or_default();
                let _name = cols.next();
                let desc = cols.next().unwrap_or_default();
                role == "image" && desc.to_lowercase().contains(what)
            });
            let header_label_shows = tree.lines()
                .take_while(|line| line.split('\t').nth(1).is_none_or(|n| n.trim_matches('\'') != "Back to the card"))
                .any(|line| {
                    let mut cols = line.split('\t');
                    let role = cols.next().unwrap_or_default();
                    let name = cols.next().unwrap_or_default();
                    role == "label" && name.to_lowercase().contains(what)
                });
            dot_shows && !header_label_shows
        }
    };

    let words = format!("{} {}", word(), word());
    app.write("whisper/transcript.txt", &format!(" {words}\n"));
    app.write("voice/speech_seconds", "30");
    assert!(hotkey.post("/listen", None).await.0.is_success(), "WIN-6: POST /listen; expected a recording to start");
    assert!(eventually(async || state("listening").await).await,
        "WIN-6: started listening (POST /listen) with the chat in its window; expected the window's header to show it's listening; on screen: {:?}", app.on_screen().await);
    assert!(dot(&app).is_none(), "WIN-3: listening with the chat in its window; expected the dot to stay hidden; it's on screen: {}", json!(dot(&app)));

    let form = reqwest::multipart::Form::new().part("audio", reqwest::multipart::Part::bytes(b"RIFF-audio".to_vec()).file_name("rec.wav"));
    let (status, reply) = hotkey.send(hotkey.http.post(format!("{}/voice", app.url)).multipart(form)).await;
    // The fake agent echoes its whole prompt, which may carry the conversation so far before what was said.
    let said = reply["text"].as_str().unwrap_or_default().to_string();
    assert!(said.starts_with("You said: ") && said.ends_with(&words), "WIN-6: sent a recording of \"{words}\" (POST /voice) with the chat in its window; expected voice input to work, the agent's reply to \"{words}\" (the fake's \"You said: ...{words}\"); got {status} {reply}");
    assert!(eventually(async || app.spoken() == said).await, "WIN-6: asked by voice with the chat in its window; expected the reply spoken; piper was given \"{}\"", app.spoken());
    assert!(eventually(async || state("speaking").await).await,
        "WIN-6: the reply being spoken with the chat in its window; expected the window's header to show it's speaking; on screen: {:?}", app.on_screen().await);

    app.write("agent/claude_mode", "hang");
    let thinking = tokio::spawn(async move { hotkey.post("/command", Some(json!({"text": "think it over", "speak": "none"}))).await });
    assert!(eventually(async || state("thinking").await && state("1 running").await).await,
        "WIN-6: sent a command (POST /command) the agent takes long over, with the chat in its window; expected the window's header to show it's thinking with 1 running; on screen: {:?}", app.on_screen().await);
    thinking.abort();
}

/// WIN-4, WIN-7
#[tokio::test]
async fn f11_makes_the_window_fullscreen_and_back() {
    let (app, last) = open(3).await;

    let card: Vec<Value> = windows(&app);
    for window in &card {
        x(&app, &["key", &id(window), "F11"]);
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let now = windows(&app);
    assert_eq!(json!(now), json!(card), "WIN-7: pressed F11 with the chat in its card; expected nothing to change; its windows were {}, and are {}", json!(card), json!(now));
    assert!(shows(&app, "Pop out").await, "WIN-7: pressed F11 in the card; expected the chat still in the card; on screen: {:?}", app.on_screen().await);

    let window = pop_out(&app).await;
    let was = place(&window);
    let [width, height] = screen(&app);
    let window_id = id(&window);
    let full = async || chat_window(&app).is_some_and(|w| w["fullscreen"] == true && place(&w)[2..] == [width, height]);
    let back = async || chat_window(&app).is_some_and(|w| w["fullscreen"] == false && place(&w)[2..] == was[2..]);

    x(&app, &["key", &window_id, "F11"]);
    assert!(eventually(full).await, "WIN-7: pressed F11 in the chat's window ({}x{}); expected it fullscreen on the {width}x{height} screen; it's {}", was[2], was[3], json!(chat_window(&app)));
    x(&app, &["key", &window_id, "F11"]);
    assert!(eventually(back).await, "WIN-7: pressed F11 again in the fullscreen window; expected it back to {}x{}; it's {}", was[2], was[3], json!(chat_window(&app)));

    x(&app, &["key", &window_id, "F11"]);
    assert!(eventually(full).await, "WIN-7: pressed F11 in the chat's window; expected it fullscreen; it's {}", json!(chat_window(&app)));
    x(&app, &["key", &window_id, "Escape"]);
    assert!(eventually(back).await, "WIN-7: pressed Escape in the fullscreen window; expected it back to {}x{}; it's {}", was[2], was[3], json!(chat_window(&app)));

    x(&app, &["key", &window_id, "Escape"]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(chat_window(&app).is_some() && shows(&app, "Back to the card").await && shows(&app, "Send").await,
        "WIN-7: pressed Escape in the chat's window (not fullscreen); expected the chat to stay in its window; the window is {}, and on screen: {:?}", json!(chat_window(&app)), app.on_screen().await);

    leave_fullscreen(app, last, "window manager close").await;
}

/// WIN-4, WIN-7
#[tokio::test]
async fn f11_back_to_card_while_fullscreen() {
    let (app, last) = open(3).await;
    pop_out(&app).await;
    leave_fullscreen(app, last, "Back to the card").await;
}

/// WIN-4, WIN-7
#[tokio::test]
async fn f11_restart_while_fullscreen() {
    let (app, last) = open(3).await;
    pop_out(&app).await;
    leave_fullscreen(app, last, "restart").await;
}

async fn leave_fullscreen(app: App, last: String, action: &str) {
    let [width, height] = screen(&app);
    let full = async || chat_window(&app).is_some_and(|w| w["fullscreen"] == true && place(&w)[2..] == [width, height]);
    let current = id(&chat_window(&app).unwrap());
    // A fresh non-default rectangle distinguishes restoration from a new window's defaults.
    let wanted = [number(10, width / 5), number(10, height / 5),
                  number(width * 3 / 5, width * 3 / 4), number(height / 2, height * 3 / 4)];
    let coords = wanted.map(|v| v.to_string());
    let mut args = vec!["move", &current];
    args.extend(coords.iter().map(String::as_str));
    x(&app, &args);
    let restored = async || chat_window(&app).is_some_and(|w| w["fullscreen"] == false && place(&w) == wanted);
    assert!(eventually(restored).await,
        "WIN-4: moved window before F11 to {wanted:?}; got {:?}", chat_window(&app));
    tokio::time::sleep(Duration::from_millis(500)).await;
    x(&app, &["key", &current, "F11"]);
    assert!(eventually(full).await, "WIN-7: pressed F11 before {action}; expected fullscreen, got {:?}", chat_window(&app));
    if action == "restart" {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let app = app.restart(&[]).await;
        assert!(eventually(async || chat_window(&app).is_some_and(|w| w["fullscreen"] == false && place(&w) == wanted)).await,
            "WIN-4, WIN-7: restarted while fullscreen; expected non-fullscreen window at pre-F11 {wanted:?}, got {:?}", windows(&app));
        return;
    }
    let button = action == "Back to the card";
    if button {
        assert!(eventually(async || shows(&app, action).await).await,
            "WIN-2, WIN-7: expected Back to the card in fullscreen; saw {:?}", app.on_screen().await);
        app.click(action).await;
    } else {
        x(&app, &["close", &current]);
    }
    assert!(eventually(async || chat_window(&app).is_none() && dot(&app).is_some()).await,
        "WIN-4, WIN-7: {action} while fullscreen; expected window gone and dot back, saw {:?}", windows(&app));
    if !button { app.click_dot().await; }
    let reopened = id(&pop_out(&app).await);
    let did = format!("WIN-4, WIN-7: {action} while fullscreen, then popped out again");
    assert!(eventually(restored).await,
        "{did}; expected non-fullscreen window at pre-F11 {wanted:?}, got {:?}", chat_window(&app));
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&last))).await,
        "{did}; expected same conversation ending {last}, saw {:?}", app.on_screen().await);
    x(&app, &["key", &reopened, "F11"]);
    assert!(eventually(full).await, "{did}; pressed F11, expected fullscreen, got {:?}", chat_window(&app));
    x(&app, &["key", &reopened, "Escape"]);
    assert!(eventually(restored).await,
        "{did}; pressed F11 then Escape, expected non-fullscreen window at {wanted:?}, got {:?}", chat_window(&app));
}
