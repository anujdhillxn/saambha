use super::*;

/// The header bar's place against the sidebar's and the conversation's, wherever the chat shows.
async fn header_spans_sidebar_and_conversation(app: &App, where_: &str) {
    const BUTTON: &[&str] = &["button", "push button", "toggle button"];
    // The spec doesn't name the sidebar toggle: it's the header's leftmost button.
    let toggle_name = sidebar_toggle(app, where_).await;
    let tree = ask(app, &["tree"]).await;
    let find = |name: &str, roles: &[&str]| extents(&tree, roles, name)
        .unwrap_or_else(|| panic!("CHAT-6: with the chat in its {where_}, expected {name:?} on screen; the accessibility tree:\n{tree}"));
    let toggle = find(&toggle_name, BUTTON);
    let host = find("Host", BUTTON);
    assert!(host[1] < toggle[1]+toggle[3] && toggle[1] < host[1]+host[3], "CHAT-6 SRV-10: {where_}: expected Host {host:?} level with header toggle {toggle:?}");
    let new = find("New conversation", BUTTON);
    let send = find("Send", BUTTON);
    let mut header = vec![("the sidebar toggle", toggle)];
    // In the window, the header is its title bar, with the window's controls at its right end (WIN-1).
    let last = "Close";
    header.push(if where_ == "card" { ("Pop out", find("Pop out", BUTTON)) } else { ("Back to the card", find("Back to the card", BUTTON)) });
    let end = if where_ == "card" { find(last, BUTTON) } else {
        button_starting(&tree, CONTROLS[2].1).map(|(_, at)| at)
            .unwrap_or_else(|| panic!("CHAT-6, WIN-1: with the chat in its window, expected the window's close control (a button named Close…) at the right of its header; the accessibility tree:\n{tree}"))
    };
    // Measure the shortest container spanning both ends of the header.
    let bar = tree.lines().filter_map(|line| extents(line, &["panel"], ""))
        .filter(|[x, y, w, h]| *x <= toggle[0] && x + w >= end[0] + end[2]
            && [toggle, end].iter().all(|at| (*y..y + h).contains(&(at[1] + at[3] / 2))))
        .min_by_key(|at| at[3]);
    assert_eq!(bar.map(|at| at[3]), Some(36),
        "CHAT-6: opened the chat in its {where_}; expected a 36 px header spanning the sidebar toggle {toggle:?} and Close {end:?}; found {bar:?} (x, y, width, height); tree:\n{tree}");
    header.push((last, end));
    let below = new[1].min(send[1]);
    for (name, at) in &header {
        assert!(at[1] + at[3] <= below,
            "CHAT-6: with the chat in its {where_}, expected the header bar above both the sidebar and the conversation; its {name} button spans y {} to {}, but the sidebar's New conversation starts at y {} and the conversation's Send at y {}",
            at[1], at[1] + at[3], new[1], send[1]);
    }
    let sidebar_right = new[0] + new[2];
    assert!(toggle[0] < sidebar_right,
        "CHAT-6: with the chat in its {where_}, expected the header bar to span the sidebar too, its sidebar toggle at the left above the sidebar; the toggle starts at x {}, right of the sidebar's New conversation (x {} to {sidebar_right})", toggle[0], new[0]);
    let end = header.last().unwrap().1;
    assert!(end[0] >= send[0],
        "CHAT-6: with the chat in its {where_}, expected the header bar to span the conversation's width, its {last} button at the right; {last} starts at x {}, left of the conversation's Send (x {})", end[0], send[0]);
    assert!(new[0] + new[2] <= send[0],
        "CHAT-6: with the chat in its {where_}, expected the sidebar on the left of the conversation, below the header; New conversation spans x {} to {}, Send starts at x {}", new[0], new[0] + new[2], send[0]);
}

/// CHAT-6, SRV-10
#[tokio::test]
async fn the_header_bar_spans_the_sidebar_and_the_conversation() {
    let (app, _) = open(3).await;
    header_spans_sidebar_and_conversation(&app, "card").await;
    pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    header_spans_sidebar_and_conversation(&app, "window").await;
}


/// The window's own controls in its header, by the start of their names (the maximize one may read Restore).
const CONTROLS: [(&str, &[&str]); 3] = [("minimize", &["Minimi"]), ("maximize", &["Maximi", "Restore", "Unmaximi"]), ("close", &["Close"])];

/// The first button in [tree] whose name starts with one of [starts], with its name and extents.
fn button_starting(tree: &str, starts: &[&str]) -> Option<(String, [i64; 4])> {
    tree.lines().find_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || !["button", "push button"].contains(&cols[0]) { return None; }
        let name = cols[1].trim_matches(['\'', '"']);
        if !starts.iter().any(|s| name.starts_with(s)) { return None; }
        extents(tree, &[cols[0]], name).map(|at| (name.to_string(), at))
    })
}

/// WIN-1
#[tokio::test]
async fn the_windows_title_bar_is_the_chats_header() {
    let (app, _) = open(3).await;
    let window = pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    assert_eq!(window["decorated"], false,
        "WIN-1: clicked Pop out; expected the chat's header bar to be the window's title bar, so the window asks for no title bar of the window manager's own (_MOTIF_WM_HINTS decorations off, or client-side decorations); it leaves the window manager to draw one: {window}");

    // The header, left to right: sidebar toggle, title; status, Back to the card, minimize, maximize, close.
    let all_there = eventually(async || {
        let tree = ask(&app, &["tree"]).await;
        CONTROLS.iter().all(|(_, starts)| button_starting(&tree, starts).is_some())
    }).await;
    let tree = ask(&app, &["tree"]).await;
    assert!(all_there, "WIN-1: clicked Pop out; expected the window's minimize, maximize and close controls in the chat's header (buttons named Minimize, Maximize, Close); the accessibility tree:\n{tree}");
    let find = |name: &str, roles: &[&str]| extents(&tree, roles, name)
        .unwrap_or_else(|| panic!("WIN-1: with the chat in its window, expected {name:?} in its header; the accessibility tree:\n{tree}"));
    const BUTTON: &[&str] = &["button", "push button", "toggle button"];
    let toggle_name = sidebar_toggle(&app, "window").await;
    let toggle = find(&toggle_name, BUTTON);
    let back = find("Back to the card", BUTTON);
    let status = tree.lines().find_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        let at = extents(line, &[cols[0]], cols.get(1)?.trim_matches(['\'', '"']))?;
        (cols.get(2)? .trim_matches(['\'', '"']) == "Ready" && at[0] > toggle[0] && at[0] < back[0] && at[1] < back[1] + back[3]).then_some(at)
    }).unwrap_or_else(|| panic!("WIN-1: with the chat in its window, ready, expected its status indicator (described Ready) in the header left of Back to the card; the accessibility tree:\n{tree}"));
    assert!(extents(&tree, BUTTON, "Menu").is_none(), "CHAT-6, WIN-1: with the chat in its window, expected no menu button in its header; the accessibility tree:\n{tree}");
    let mut row = vec![(format!("the sidebar toggle ({toggle_name})"), toggle), ("the status indicator".to_string(), status),
        ("Back to the card".to_string(), back)];
    for (what, starts) in CONTROLS {
        let (name, at) = button_starting(&tree, starts).unwrap();
        row.push((format!("the {what} control ({name})"), at));
    }
    let width = place(&window)[2];
    let middle = |at: &[i64; 4]| at[1] + at[3] / 2;
    for pair in row.windows(2) {
        let ((a, at_a), (b, at_b)) = (&pair[0], &pair[1]);
        assert!(at_a[0] + at_a[2] <= at_b[0] + 1,
            "WIN-1: expected the window's header to read, left to right: sidebar toggle, title; status, Back to the card, minimize, maximize, close; {a} spans x {} to {}, but {b} starts at x {}", at_a[0], at_a[0] + at_a[2], at_b[0]);
    }
    for (name, at) in &row {
        assert!((middle(at) - middle(&back)).abs() <= back[3] && at[1] < 80,
            "WIN-1: expected {name} in the window's header, its top bar, in one row with Back to the card (y {} to {}); it spans y {} to {}", back[1], back[1] + back[3], at[1], at[1] + at[3]);
    }
    assert!(row[0].1[0] < width / 4, "WIN-1: expected the sidebar toggle at the left of the {width}-pixel-wide window's title bar; it starts at x {}", row[0].1[0]);
    let close = row.last().unwrap().1;
    assert!(close[0] + close[2] > width * 3 / 4, "WIN-1: expected the close control at the right of the {width}-pixel-wide window's title bar; it ends at x {}", close[0] + close[2]);

    // Dragging the title bar moves the window: grab it between the sidebar toggle and the status indicator.
    let before = place(&chat_window(&app).unwrap());
    let grab = [(toggle[0] + toggle[2] + status[0]) / 2, middle(&toggle)];
    let [dx, dy] = [number(40, 120), number(30, 90)];
    let out = x(&app, &["drag", &id(&window), &grab[0].to_string(), &grab[1].to_string(), &dx.to_string(), &dy.to_string()]);
    assert!(out.status.success(), "support/windows.py drag failed: {}", String::from_utf8_lossy(&out.stderr));
    let moved = |w: &Value| { let p = place(w); (p[0] - before[0] - dx).abs() <= 10 && (p[1] - before[1] - dy).abs() <= 10 && p[2..] == before[2..] };
    assert!(eventually(async || chat_window(&app).is_some_and(|w| moved(&w))).await,
        "WIN-1: dragged the window's title bar (the chat's header, at x {}, y {} in the window) by {dx}, {dy} pixels; expected the window moved by as much, from {}; it's at {}",
        grab[0], grab[1], json!(before), json!(chat_window(&app).map(|w| place(&w))));

    // Its maximize control maximizes it.
    let (maximize, _) = button_starting(&tree, CONTROLS[1].1).unwrap();
    app.click(&maximize).await;
    let [sw, sh] = screen(&app);
    assert!(eventually(async || chat_window(&app).is_some_and(|w| w["maximized"] == true && place(&w)[2..] == [sw, sh])).await,
        "WIN-1: clicked the maximize control ({maximize}) in the window's header; expected the window maximized, filling the {sw}x{sh} screen; it's {}", json!(chat_window(&app)));

    // Its minimize control minimizes it, the chat staying in the window.
    let (minimize, _) = button_starting(&tree, CONTROLS[0].1).unwrap();
    app.click(&minimize).await;
    assert!(eventually(async || chat_window(&app).is_none()).await,
        "WIN-1: clicked the minimize control ({minimize}) in the window's header; expected the window minimized (off screen); it's still shown: {}", json!(chat_window(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(dot(&app).is_none(), "WIN-3: minimized the chat's window; expected the chat still in it and the dot hidden; the dot is on screen: {}", json!(dot(&app)));
}
