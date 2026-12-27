use super::{App, Node, eventually, nodes, desktop};

pub async fn hidden(app: &App, did: &str) {
    let screen = app.on_screen().await;
    assert!(!screen.iter().any(|s| matches!(s.as_str(), "Previous"|"Next"|"1 / 1")),
        "{did}; expected no paginator on one page; saw {screen:?}");
}

fn rows(tree: &[Node], names: &[String], spec: &str) -> Vec<String> {
    let mut found = vec![];
    for node in tree {
        let relevant = match spec {
            "TASK-3" | "TASK-5" => node.name.contains("Finished") && node.role != "label",
            _ => tree.iter().any(|r| r.role == "list item" && r.holds(node)),
        };
        if relevant {
            for name in names {
                if node.name.contains(name) && !found.contains(name) { found.push(name.clone()); }
            }
        }
    }
    found
}

pub async fn pop_out(app: &App, spec: &str) {
    app.click("Pop out").await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s == "Back to the card")).await,
        "{spec}, WIN-1: clicked Pop out to resize the chat; expected window, got {:?}", app.on_screen().await);
}

async fn height(app: &App, spec: &str, h: &str) {
    let x = |args: &[&str]| {
        let mut cmd = std::process::Command::new("python3");
        cmd.arg("support/windows.py").arg(app.pid().to_string()).args(args);
        app.apply_display_env(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{spec}: expected X window operation {args:?} to succeed: {out:?}");
        out.stdout
    };
    let windows: Vec<serde_json::Value> = serde_json::from_slice(&x(&["list"])).unwrap();
    let win = windows.iter().filter(|w| w["shown"] == true).max_by_key(|w| w["width"].as_u64()).unwrap_or_else(|| panic!("{spec}: expected chat window; got {windows:?}"));
    x(&["move", &win["id"].to_string(), "0", "0", &win["width"].to_string(), h]);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
}

// Names in expected order, except Tasks whose order is unspecified.
pub async fn check(app: &App, spec: &str, names: &[String]) {
    let nested = matches!(spec, "CHAT-19"|"TASK-5");
    let did = format!("{spec}: opened list with entries {names:?}");
    let capacity = if nested { 10 } else {
        height(app, spec, "600").await;
        let small = rows(&nodes(app).await, names, spec);
        height(app, spec, "950").await;
        assert!(eventually(async || {
            let n = rows(&nodes(app).await, names, spec).len();
            !small.is_empty() && n > small.len() && n < names.len()
        }).await, "{did}; expected at least one row and more rows per page after resizing from 600 to 950px; got {small:?} then {:?}", app.on_screen().await);
        rows(&nodes(app).await, names, spec).len()
    };
    // On Conversations, defer verifying the displayed total until we see
    // how many rows fit on the first page without the Pinned heading.
    let total = if spec == "CHAT-36" {
        let screen = app.on_screen().await;
        screen.iter().find_map(|s| s.strip_prefix("1 / ")?.parse::<usize>().ok())
            .filter(|n| (2..=names.len()).contains(n))
            .unwrap_or_else(|| panic!("{did}; expected 1 / <total> on overflow; saw {screen:?}"))
    } else {
        names.len().div_ceil(capacity)
    };
    if total == 1 {
        assert!(eventually(async || rows(&nodes(app).await, names, spec) == names).await,
            "{did}; expected all ten newest first, got {:?}", app.on_screen().await);
        hidden(app, &did).await;
        return;
    }
    let mut seen = vec![];
    let mut later_capacity = capacity;
    for page in (1..=total).chain([total-1]) {
        let indicator = format!("{page} / {total}");
        // Only page one has the Pinned heading. Later pages may fit more rows.
        if spec == "CHAT-36" && page == 2 && seen.len() == capacity {
            assert!(eventually(async || app.on_screen().await.contains(&indicator)).await,
                "{did}; pressed Next, expected {indicator}, saw {:?}", app.on_screen().await);
            later_capacity = rows(&nodes(app).await, names, spec).len();
            let remaining = names.len() - capacity;
            let minimum = capacity.min(remaining);
            assert!(later_capacity >= minimum, "{did}; expected at least {minimum} rows without Pinned; got {later_capacity}");
            assert_eq!(total, 1 + remaining.div_ceil(later_capacity),
                "{did}; expected total for {capacity} rows on page one and {later_capacity} per later page; saw {indicator}");
        }
        let start = if page == 1 { 0 } else { capacity + (page-2)*later_capacity };
        let expected = &names[start..names.len().min(start + if page == 1 { capacity } else { later_capacity })];
        let valid = async || {
            let tree = nodes(app).await;
            let got = rows(&tree, names, spec);
            let ordered = if spec == "TASK-4" {
                if seen.len() == names.len() {got == seen[start..start+capacity]}
                else {got.len() == expected.len() && got.iter().all(|n| !seen.contains(n))}
            } else {got == expected};
            ordered && tree.iter().any(|n| n.name == indicator) &&
                ["Previous", "Next"].iter().all(|b| tree.iter().any(|n| n.name == *b && n.role.contains("button")))
        };
        let want = if spec == "TASK-4" {
            format!("{} distinct tasks for this page", expected.len())
        } else {
            format!("{expected:?} newest first")
        };
        assert!(eventually(valid).await,
            "{did}; expected Previous, {indicator}, Next and {want}; got rows {:?}, screen {:?}",
            rows(&nodes(app).await, names, spec), app.on_screen().await);
        if seen.len() == names.len(){ break; }
        seen.extend(rows(&nodes(app).await, names, spec));
        let button = if page == total {"Previous"} else {"Next"};
        let _ = desktop(app.pid(), &["press", button]).await;
    }
}
