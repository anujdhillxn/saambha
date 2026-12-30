use super::{App, Node, eventually, nodes, desktop};

pub async fn hidden(app: &App, did: &str) {
    let screen = app.on_screen().await;
    assert!(!screen.iter().any(|s| matches!(s.as_str(), "Show more…"|"Previous"|"Next")),
        "{did}; expected no Show more… when everything fits; saw {screen:?}");
}

fn relevant(tree: &[Node], node: &Node, spec: &str) -> bool {
    match spec {
            "TASK-3" | "TASK-5" => node.name.contains("Finished") && node.role != "label",
            _ => tree.iter().any(|r| r.role == "list item" && r.holds(node)),
    }
}

fn rows(tree: &[Node], names: &[String], spec: &str) -> Vec<String> {
    let mut found = vec![];
    for node in tree {
        if relevant(tree, node, spec) {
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
    const MORE: &str = "Show more…";
    let mut count = if nested { 10 } else {
        height(app, spec, "600").await;
        let small = rows(&nodes(app).await, names, spec).len();
        assert!((1..names.len()).contains(&small),
            "{did}; expected at least one row and overflow at 600px, got {small}");
        small
    };
    let mut seen = vec![];
    let mut clicks = 0;
    let mut grew = nested;
    loop {
        let more = count < names.len();
        let valid = async || {
            let tree = nodes(app).await;
            let got = rows(&tree, names, spec);
            let ordered = if spec == "TASK-4" {
                got.len() == count && got.starts_with(&seen)
            } else { got == names[..count] };
            let buttons = tree.iter().filter(|n| n.name == MORE && n.role.contains("button"))
                .filter(|button| !tree.iter().any(|row| row.at[1] >= button.at[1]
                    && relevant(&tree, row, spec) && names.iter().any(|name| row.name.contains(name))))
                .count();
            ordered && buttons == usize::from(more) && (more || !tree.iter().any(|n| n.name == MORE))
        };
        assert!(eventually(valid).await,
            "{did}; after {clicks} activations expected {count} cumulative rows in order and Show more… below them present={more}; got {:?}, screen {:?}",
            rows(&nodes(app).await, names, spec), app.on_screen().await);
        if !more { break; }
        seen = rows(&nodes(app).await, names, spec);
        if !grew {
            height(app, spec, "950").await;
            let larger = rows(&nodes(app).await, names, spec).len();
            assert!(larger > count && larger < names.len(),
                "{did}; grew from 600 to 950px; expected more than {count} rows and overflow, got {larger}");
            count = larger;
            grew = true;
            continue;
        }
        let out = desktop(app.pid(), &["activate-button", MORE]).await;
        assert!(out.status.success(), "{did}; expected keyboard focus and Space activation on {MORE} after {count} rows; got {out:?}");
        clicks += 1;
        count = (2 * count).min(names.len());
        if spec == "CHAT-36" && clicks == 1 {
            assert!(eventually(async || rows(&nodes(app).await, names, spec).len() == count).await,
                "{did}; expected {count} after first activation before shrinking, got {:?}", app.on_screen().await);
            height(app, spec, "600").await;
        }
    }
}
