use super::*;

/// The rail's buttons (CHAT-10), top to bottom.
const RAIL: [&str; 5] = ["Conversations", "Tasks", "Artifacts", "Agents", "Settings"];
/// The rail's button above Settings (CHAT-10), opening the logs window rather than a section.
const LOGS: &str = "Logs";
/// The detailed logs window's title (CHAT-10).
const LOGS_TITLE: &str = "Saambha logs";
/// What marks the Settings section: Harnesses, the page it opens on, is the defaults for new conversations,
/// with its Model field (CHAT-21, CHAT-23).
const SETTINGS_MARK: &str = "Model";

/// The states of the button named [name] and its description, or None if it's not on screen.
async fn button_states(app: &App, name: &str) -> Option<(Vec<String>, String)> {
    let out = desktop(app.pid(), &["states", name]).await;
    if !out.status.success() { return None; }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut states = Vec::new();
    let mut description = String::new();
    for line in text.lines() {
        match line.strip_prefix("description: ") { Some(d) => description = d.into(), None => states.push(line.to_string()) }
    }
    Some((states, description))
}

/// Whether the rail's button [name] is marked as the active one: checked, pressed or selected.
pub(super) async fn marked_active(app: &App, name: &str) -> bool {
    button_states(app, name).await.is_some_and(|(s, _)| s.iter().any(|s| ["checked", "pressed", "selected"].contains(&s.as_str())))
}

/// Which of the rail's buttons are marked active, for messages.
async fn rail_marks(app: &App) -> Vec<(&'static str, Option<Vec<String>>)> {
    let mut marks = Vec::new();
    for name in RAIL { marks.push((name, button_states(app, name).await.map(|(s, _)| s))); }
    marks
}

/// Where the rail's buttons sit, top to bottom, checking they're all there, in order, at the far left
/// below the header; [where_] and [sidebar] (open or closed) for messages.
async fn rail_in_place(app: &App, where_: &str, sidebar: &str) -> [[i64; 4]; 5] {
    let tree = ask(app, &["tree"]).await;
    let at = RAIL.map(|name| extents(&tree, ANY_BUTTON, name)
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's {name} button on screen; the accessibility tree:\n{tree}")));
    let toggle_name = sidebar_toggle(app, where_).await;
    let toggle = extents(&tree, ANY_BUTTON, &toggle_name)
        .unwrap_or_else(|| panic!("CHAT-6: with the chat in its {where_} and the sidebar {sidebar}, expected the header's sidebar toggle ({toggle_name:?}) on screen; the accessibility tree:\n{tree}"));
    // CHAT-6: the sidebar toggle aligns horizontally with the rail's icon buttons below it.
    assert!(((toggle[0] * 2 + toggle[2]) - (at[0][0] * 2 + at[0][2])).abs() <= 2,
        "CHAT-6: with the chat in its {where_} and the sidebar {sidebar}, expected the sidebar toggle to align horizontally with the rail's Conversations button; toggle is x {}..{}, Conversations is x {}..{}",
        toggle[0], toggle[0] + toggle[2], at[0][0], at[0][0] + at[0][2]);
    // CHAT-10: 9px vertical gap between the sidebar toggle and Conversations, matching consecutive rail buttons.
    let toggle_gap = at[0][1] - (toggle[1] + toggle[3]);
    assert!((toggle_gap - 9).abs() <= 1,
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected a 9px vertical gap between the sidebar toggle (y {}..{}) and Conversations (y {}), got {toggle_gap}",
        toggle[1], toggle[1] + toggle[3], at[0][1]);
    for i in 0..4 {
        assert!(at[i][1] + at[i][3] <= at[i + 1][1] + 2,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's buttons top to bottom {RAIL:?}; {} spans y {} to {}, {} starts at y {}", RAIL[i], at[i][1], at[i][1] + at[i][3], RAIL[i + 1], at[i + 1][1]);
        assert!((at[i][0] - at[i + 1][0]).abs() <= 8,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's buttons in one narrow column; {} starts at x {}, {} at x {}", RAIL[i], at[i][0], RAIL[i + 1], at[i + 1][0]);
        if i == 3 { continue; }
        let rail_gap = at[i + 1][1] - (at[i][1] + at[i][3]);
        assert!((rail_gap - toggle_gap).abs() <= 1,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the vertical gap between {} and {} ({rail_gap}px) to match the gap from the sidebar toggle to Conversations ({toggle_gap}px)", RAIL[i], RAIL[i + 1]);
    }
    let send = extents(&tree, ANY_BUTTON, "Send")
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_}, expected the conversation's Send on screen; the accessibility tree:\n{tree}"));
    let close = extents(&tree, ANY_BUTTON, "Close").or_else(|| extents(&tree, ANY_BUTTON, "Back to the card"))
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_}, expected the header's Close (card) or Back to the card (window) on screen; the accessibility tree:\n{tree}"));
    assert!(close[1] + close[3] <= at[0][1],
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail below the header bar; the header's right-hand button spans y {} to {}, the rail's Conversations starts at y {}", close[1], close[1] + close[3], at[0][1]);
    // CHAT-10: Logs directly above Settings, in the rail's column.
    let logs = extents(&tree, ANY_BUTTON, LOGS)
        .unwrap_or_else(|| panic!("CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's {LOGS} button on screen; the accessibility tree:\n{tree}"));
    let settings = at[4];
    for icon in at.into_iter().chain([logs]) {
        assert!(((toggle[0]*2 + toggle[2]) - (icon[0]*2 + icon[2])).abs() <= 2, "CHAT-6: {where_}, {sidebar}; expected seven aligned centres; toggle {toggle:?}, rail {at:?}, logs {logs:?}");
    }
    let between = settings[1] - (logs[1] + logs[3]);
    assert!(between >= -1 && between <= toggle_gap + 1 && (logs[0] - settings[0]).abs() <= 8 && logs[1] > at[3][1] + at[3][3],
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail's {LOGS} button directly above Settings, below Agents, in the rail's column; Logs is at {logs:?}, Settings at {settings:?}, Agents at {:?} (x, y, width, height)", at[3]);
    assert!(at[0][0] + at[0][2] <= send[0],
        "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail left of the conversation; Conversations spans x {} to {}, Send starts at x {}", at[0][0], at[0][0] + at[0][2], send[0]);
    // At the far left: nothing on screen below the header starts left of it.
    let leftmost = tree.lines().filter_map(|line| {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 5 || ["frame", "panel", "filler", "scroll pane", "viewport", "window", "scroll bar", "separator"].contains(&cols[0]) { return None; }
        let n: Vec<i64> = cols[4].trim_matches(['(', ')']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
        (n.len() == 4 && n[2] > 0 && n[1] >= at[0][1]).then(|| (n[0], format!("{} {}", cols[0], cols[1])))
    }).min_by_key(|(x, _)| *x);
    if let Some((x, what)) = leftmost {
        assert!(at[0][0] <= x,
            "CHAT-10: with the chat in its {where_} and the sidebar {sidebar}, expected the rail on the far left; {what} starts at x {x}, left of the rail (x {})", at[0][0]);
    }
    at
}

/// Clicks the rail's [name] and checks the sidebar opens on its section, [name] marked active and the others not.
async fn open_section(app: &App, name: &str, where_: &str, had: &str, task: &str) {
    app.click(name).await;
    let others: Vec<&str> = RAIL.into_iter().filter(|n| *n != name).collect();
    let marked = async || {
        if !marked_active(app, name).await { return false; }
        for other in &others { if marked_active(app, other).await { return false; } }
        true
    };
    assert!(eventually(marked).await,
        "CHAT-10: with the chat in its {where_} ({had}), clicked the rail's {name}; expected {name} alone marked active (checked, pressed or selected); the rail's states: {:?}", rail_marks(app).await);
    let section = async || {
        let shown = app.on_screen().await;
        let new = shown.iter().any(|s| s == "New conversation");
        let listed = shown.iter().any(|s| s.contains(task));
        match name { "Conversations" => new, "Tasks" => !new && listed, "Artifacts" => !new && !listed && shown.iter().any(|s| s == "No artifacts"), "Agents" => !new && !listed && !shown.iter().any(|s| s == SETTINGS_MARK), _ => !new && !listed && shown.iter().any(|s| s == SETTINGS_MARK) }
    };
    let wanted = match name {
        "Conversations" => "the conversation list and New conversation".to_string(),
        "Tasks" => format!("the scheduled tasks (task {task:?}), and not New conversation"),
        "Artifacts" => "No artifacts".into(),
        "Agents" => "the named agents".into(),
        _ => format!("the Settings section (Harnesses, with its {SETTINGS_MARK:?} field), neither New conversation nor task {task:?}"),
    };
    assert!(eventually(section).await,
        "CHAT-10: with the chat in its {where_} ({had}), clicked the rail's {name}; expected the sidebar to show {wanted}; on screen: {:?}", app.on_screen().await);
}

/// Closed: no section's content shown, and no rail button marked active.
async fn sidebar_closed(app: &App, task: &str) -> bool {
    for name in RAIL { if marked_active(app, name).await { return false; } }
    let shown = app.on_screen().await;
    !shown.iter().any(|s| s == "New conversation" || s == "No artifacts" || s == SETTINGS_MARK || s.contains(task))
}

/// The rail, its sections, its active marks and the toggle, wherever the chat shows; [task] a task that's run.
async fn rail_works(app: &App, where_: &str, task: &str) {
    rail_in_place(app, where_, "open").await;
    assert!(eventually(async || marked_active(app, "Conversations").await && !marked_active(app, "Tasks").await && !marked_active(app, "Agents").await).await,
        "CHAT-10: opened the chat in its {where_}; expected it on Conversations, the rail's Conversations alone marked active (checked, pressed or selected); the rail's states: {:?}", rail_marks(app).await);
    assert!(app.on_screen().await.iter().any(|s| s == "New conversation"),
        "CHAT-10: opened the chat in its {where_}; expected the sidebar on Conversations (its New conversation); on screen: {:?}", app.on_screen().await);

    // Each section in a random order, then clicking the active one leaves the sidebar open on it.
    let mut order = RAIL.to_vec();
    let n = RandomState::new().hash_one(3u8) as usize;
    order.rotate_left(n % RAIL.len());
    if n % 2 == 1 { order.swap(1, 2); }
    let mut had = "the sidebar on Conversations".to_string();
    for name in &order {
        open_section(app, name, where_, &had, task).await;
        had = format!("the sidebar on {name}");
    }
    let last = *order.last().unwrap();
    open_section(app, last, where_, &format!("{had}, clicking the active {last} again"), task).await;

    // Only the header's toggle closes it.
    let toggle = sidebar_toggle(app, where_).await;
    // Once: clicking renames it (it reads Show… once the sidebar's closed), so a retry wouldn't find it.
    desktop(app.pid(), &["click", &toggle]).await;
    assert!(eventually(async || sidebar_closed(app, task).await).await,
        "CHAT-10: with the chat in its {where_} ({had}), clicked the header's sidebar toggle ({toggle:?}); expected the sidebar closed (no section shown, no rail button marked active); on screen: {:?}; the rail's states: {:?}", app.on_screen().await, rail_marks(app).await);
    rail_in_place(app, where_, "closed").await;

    // Closed, a rail button opens the sidebar on its section.
    let pick = order[0];
    open_section(app, pick, where_, "the sidebar closed", task).await;

    // The header's toggle closes it, and opens it again on the section last shown.
    let toggle = sidebar_toggle(app, where_).await;
    // Once: clicking renames it (it reads Show… once the sidebar's closed), so a retry wouldn't find it.
    desktop(app.pid(), &["click", &toggle]).await;
    assert!(eventually(async || sidebar_closed(app, task).await).await,
        "CHAT-10: with the chat in its {where_} (the sidebar on {pick}), clicked the header's sidebar toggle ({toggle:?}); expected the sidebar closed (no section shown, no rail button marked active); on screen: {:?}; the rail's states: {:?}", app.on_screen().await, rail_marks(app).await);
    rail_in_place(app, where_, "closed").await;
    let toggle = sidebar_toggle(app, where_).await;
    // Once: clicking renames it (it reads Show… once the sidebar's closed), so a retry wouldn't find it.
    desktop(app.pid(), &["click", &toggle]).await;
    let section = async || {
        let shown = app.on_screen().await;
        let new = shown.iter().any(|s| s == "New conversation");
        let listed = shown.iter().any(|s| s.contains(task));
        marked_active(app, pick).await && match pick { "Conversations" => new, "Tasks" => !new && listed, "Artifacts" => !new && !listed && shown.iter().any(|s| s == "No artifacts"), "Agents" => !new && !listed && !shown.iter().any(|s| s == SETTINGS_MARK), _ => !new && !listed && shown.iter().any(|s| s == SETTINGS_MARK) }
    };
    assert!(eventually(section).await,
        "CHAT-10: with the chat in its {where_}, closed the sidebar on {pick} with the header's toggle, then clicked the toggle ({toggle:?}) again; expected the sidebar open again on {pick}, {pick} marked active; on screen: {:?}; the rail's states: {:?}", app.on_screen().await, rail_marks(app).await);
}

/// Runs scheduled task [task]; what was sent, for messages.
async fn run_task(app: &App, task: &str) -> String {
    let body = json!({"text": format!("{} {}", word(), word()), "speak": "none", "task": task});
    let sent = format!("POST /command {body}");
    let (status, reply) = app.device(HERE).post("/command", Some(body)).await;
    assert_eq!(status, reqwest::StatusCode::OK, "CHAT-10: ran a scheduled task, {sent}; expected 200, got {status} {reply}");
    sent
}

/// CHAT-10
#[tokio::test]
async fn the_rail_picks_the_sidebars_section_in_the_card_and_the_window() {
    let session = format!("conversation-{}", word());
    let (history, _) = conversation(&session, 3);
    let app = App::start_with_wm("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    assert!(eventually(async || shows(&app, "Pop out").await).await, "WIN-1: opened the chat in its card; expected its Pop out; on screen: {:?}", app.on_screen().await);
    let task = format!("task-{}", word());
    run_task(&app, &task).await;
    rail_works(&app, "card", &task).await;
    // The window opens as the chat does, on Conversations: start it afresh, on the same files.
    let app = app.restart(&[("OPEN_CONVERSATION", &session)]).await;
    assert!(eventually(async || shows(&app, "Pop out").await).await, "WIN-1: restarted; expected the chat's Pop out; on screen: {:?}", app.on_screen().await);
    pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    rail_works(&app, "window", &task).await;
}

/// The shown logs windows.
fn logs_windows(app: &App) -> Vec<Value> {
    windows(app).into_iter().filter(|w| w["title"] == LOGS_TITLE).collect()
}

/// What's marked active in the rail and whether each section's content shows, for comparing before and after.
async fn sidebar_state(app: &App, task: &str) -> (Vec<(&'static str, bool)>, bool, bool, bool) {
    let mut marks = Vec::new();
    for name in RAIL { marks.push((name, marked_active(app, name).await)); }
    let shown = app.on_screen().await;
    (marks, shown.iter().any(|s| s == "New conversation"), shown.iter().any(|s| s.contains(task)), shown.iter().any(|s| s == SETTINGS_MARK))
}

/// CHAT-10
#[tokio::test]
async fn the_rails_logs_button_opens_the_logs_window_leaving_the_sidebar_be() {
    let (app, _) = open(2).await;
    let task = format!("task-{}", word());
    run_task(&app, &task).await;
    let (states, _) = button_states(&app, LOGS).await
        .unwrap_or_else(|| panic!("CHAT-10: opened the chat in its card; expected a button named {LOGS} in the rail"));
    // Its tooltip isn't checked: the toolkit doesn't expose tooltips to the accessibility tree (Settings' shows none either).
    assert!(states.iter().any(|s| s == "focusable"), "CHAT-10: expected the rail's {LOGS} button keyboard-activatable (focusable); its states: {states:?}");
    assert!(logs_windows(&app).is_empty(), "test setup: opened the chat; expected no {LOGS_TITLE:?} window yet; windows: {}", json!(windows(&app)));

    // On a section other than Conversations, so that a change would show.
    let section = ["Tasks", "Agents", "Settings"][RandomState::new().hash_one(5u8) as usize % 3];
    open_section(&app, section, "card", "the sidebar on Conversations", &task).await;
    let before = sidebar_state(&app, &task).await;
    app.click(LOGS).await;
    let did = format!("with the chat in its card and the sidebar on {section}, clicked the rail's {LOGS}");
    assert!(eventually(async || logs_windows(&app).len() == 1).await,
        "CHAT-10: {did}; expected one window titled {LOGS_TITLE:?}; windows: {}", json!(windows(&app)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let after = sidebar_state(&app, &task).await;
    assert_eq!(after, before, "CHAT-10: {did}; expected neither the sidebar nor its section changed (rail marks, then whether Conversations', Tasks' and Settings' content show)");

    app.click(LOGS).await;
    let did = format!("{did} twice");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(logs_windows(&app).len(), 1, "CHAT-10: {did}; expected the open {LOGS_TITLE:?} window brought to the front, not a second one; windows: {}", json!(windows(&app)));
    let after = sidebar_state(&app, &task).await;
    assert_eq!(after, before, "CHAT-10: {did}; expected neither the sidebar nor its section changed");
}

/// What the Tasks button shows, besides its states: its description.
async fn tasks_button(app: &App) -> Option<(Vec<String>, String)> {
    button_states(app, "Tasks").await
}

/// Checks the Tasks button gets a dot once a task has run (something unread), and loses it once read.
async fn tasks_dot(app: &App, where_: &str) {
    let before = tasks_button(app).await;
    assert!(before.is_some(), "CHAT-10: with the chat in its {where_}, expected the rail's Tasks button; on screen: {:?}", app.on_screen().await);
    let task = format!("task-{}", word());
    let sent = run_task(app, &task).await;
    let carries = async || tasks_button(app).await.is_some_and(|(_, d)| d.to_lowercase().contains("unread"));
    assert!(eventually(carries).await,
        "CHAT-10: with the chat in its {where_}, the rail's Tasks button {before:?} (states, description); ran a scheduled task, {sent}; expected the Tasks button to carry a dot (its accessible description telling of something unread); it's {:?}", tasks_button(app).await);
    if !marked_active(app, "Tasks").await { app.click("Tasks").await; }
    assert!(eventually(async || marked_active(app, "Tasks").await && app.on_screen().await.iter().any(|s| s.contains(&task))).await,
        "CHAT-10: with the chat in its {where_}, task {task:?} ran ({sent}); opened the Tasks section; expected it listed there; on screen: {:?}", app.on_screen().await);
    // Let the sidebar settle where it'll stay before clicking it with the mouse.
    tokio::time::sleep(Duration::from_millis(700)).await;
    app.pick(&task).await;
    assert!(eventually(async || !carries().await).await,
        "CHAT-10: with the chat in its {where_}, a task {task:?} ran ({sent}), its Tasks dot shown; opened the Tasks section and picked {task:?} so nothing is unread; expected the dot gone; the Tasks button is {:?}", tasks_button(app).await);
}

/// CHAT-10
#[tokio::test]
async fn the_tasks_button_carries_a_dot_while_a_task_has_something_unread() {
    let (app, _) = open(3).await;
    tasks_dot(&app, "card").await;
    pop_out(&app).await;
    assert!(eventually(async || shows(&app, "Back to the card").await).await,
        "WIN-2: clicked Pop out; expected a Back to the card button in the window's header; on screen: {:?}", app.on_screen().await);
    tasks_dot(&app, "window").await;
}
