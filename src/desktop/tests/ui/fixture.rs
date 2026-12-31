use super::*;

/// The definition of the agent of a repo named in agent_repos, in the world's folder.
pub(super) const AGENT_MD: &str = "agent-repo/.saambha/agents/ui-agent/AGENT.md";

/// The panel of a server with a local model (for the context count and model list), a history of two
/// conversations, and a fake Ollama with two models made for Saambha.
pub(super) fn world() -> World {
    world_with(|_| {})
}

/// That, with what [seed] adds to its folder first.
pub(super) fn world_with(seed: impl FnOnce(&Path)) -> World {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let ollama = runtime.block_on(async {
        let app = axum::Router::new().route("/api/tags", axum::routing::get(|| async {
            Json(json!({"models": [{"name": "gemma4:e4b"}, {"name": "gemma4:12b-it-qat"}]}))
        })).route("/v1/chat/completions", axum::routing::post(|Json(request): Json<serde_json::Value>| async move {
            assert_eq!(request["messages"], json!([{"role":"user","content":"Reply with just the word Ready."}]));
            assert!(request.get("tools").is_none());
            Json(json!({"choices":[{"message":{"content":"Ready"}}]}))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    });
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    std::fs::write(dir.path().join("system-prompt.md"), "Be Saambha.").unwrap();
    let said = |time: f64, said: &str, reply: &str, details: &str, session: &str| {
        json!({"time": time, "said": said, "reply": reply, "details": details, "session": session}).to_string()
    };
    let history = [
        said(1_796_000_000.0, "what's the difference between git merge and git rebase", "Merge keeps both histories, rebase rewrites yours.",
             &json!({"type": "text", "text": "Merge joins the branches with a merge commit.\n\nRebase replays your commits on top of the other branch.\n\n\
                 | | Merge | Rebase |\n|---|:-:|--:|\n| History | Kept, with a commit that joins both of the branches | Rewritten |\n\nEither way the code is the same."}).to_string(), "earlier"),
        json!({"time": 1_796_100_000.0, "said": "play some music", "reply": "Playing Starboy.", "session": "current",
               "steps": ["skill spotify", {"what": "bash: Open the playlist that was asked for in the player that's running", "command": TAKEN_COMMAND}],
               "usage": {"cost_usd": 0.042, "seconds": 3.2, "turns": 2, "input_tokens": 10, "output_tokens": 300,
                         "cache_read_tokens": 20000, "cache_write_tokens": 900}}).to_string(),
        said(1_796_100_060.0, "and a much longer request that has to wrap over a few lines of the bubble it's in", "Done.", "", "current"),
        // a reply that only shows, in components: a grid of cards, with a long unbroken link, and a table
        said(1_796_100_120.0, "any new jobs", "", &json!({"type": "stack", "children": [
            {"type": "grid", "columns": 2, "children": [
                {"type": "card", "check": {"done": false}, "title": "Software Developer - Global Delta1 with a long title", "subtitle": "DRW · London",
                 "link": "https://job-boards.greenhouse.io/drweng/jobs/8336514", "tags": ["quant", "trading", "senior"],
                 "fields": {"Level": "Mid–Senior", "Posted": "3 Dec"}, "body": "Trading desk developer at a **quant** firm."},
                {"type": "card", "title": "Full Stack Engineer", "subtitle": "Palantir · London",
                 "body": "https://jobs.lever.co/palantir/c44510a1-9537-4c52-ae81-51546979fe47"}]},
            {"type": "table", "columns": ["Role", "Company", "Where"], "rows": [["SWE 4", "Netflix", "Warsaw"], ["UI Engineer", "Netflix", "Warsaw"]]},
            {"type": "list", "items": ["one", {"type": "badge", "text": "new", "tone": "good"}]},
            {"type": "choices", "text": "Which boards should I add, with a question long enough to wrap?", "multiple": true,
             "options": ["Google", "Meta, with an option long enough that it has to wrap onto another line", "Citadel"]},
            {"type": "choices", "options": ["IMAP", "OAuth"], "chosen": ["IMAP"]},
            {"type": "check", "done": true, "text": "Applied to **DRW**, with a long line that has to wrap"}]}).to_string(), "current"),
        // an agent's task, started from the current conversation, with a long title, listed under it
        said(1_796_100_180.0, "Turn strangers away with a 401, and log every attempt they make", "done: it's in.", "", "agent-task"),
        // a plain subtask, started from the current conversation, listed under it too
        said(1_796_100_190.0, "Look up the opening hours", "Nine to five.", "", "plain-subtask"),
        // two runs of a scheduled task: kept out of the Conversations list and linked from the task's view
        json!({"time": 1_796_050_000.0, "said": "check openings", "reply": "Two new roles found in London and Zurich with long details to ellipsize cleanly.", "session": "task-run-1", "automatic": true}).to_string(),
        json!({"time": 1_796_090_000.0, "said": "check openings", "reply": "", "session": "task-run-2", "automatic": true}).to_string(),
    ].into_iter()
        // a long conversation, the last in the sidebar, an hour between exchanges, so each has its time
        .chain((0..LONG).map(|i| said(1_700_000_000.0 + 3600.0 * f64::from(i), &format!("long {i}"), "ok", "", "long")))
        .collect::<Vec<_>>();
    seed_history(&dir.path().join("saambha.sqlite3"), &history);
    std::fs::write(dir.path().join("conversation"), "current").unwrap();
    // a task that has run twice, with a long name, to list in the sidebar too
    seed_runs(&dir.path().join("saambha.sqlite3"), "a-task-with-a-rather-long-name", ["task-run-1", "task-run-2"]);
    std::fs::create_dir_all(dir.path().join("agents")).unwrap();
    std::fs::write(dir.path().join("agents/tasks.json"), json!({"agent-task": {"agent": "saambha-code", "parent": "current", "repo": "/repo",
        "rev": "abc", "workspace": {"dir": "/agents/saambha-code/tasks/agent-task", "base": "abc", "writes": [":(top)desktop"]}}}).to_string()).unwrap();
    std::fs::write(dir.path().join("subtasks.json"), json!({"plain-subtask": "current"}).to_string()).unwrap();
    std::fs::create_dir_all(dir.path().join("agent-repo/.saambha/agents/ui-agent")).unwrap();
    std::fs::write(dir.path().join(AGENT_MD), "---\nname: ui-agent\ndescription: Lays out panels\nharness: claude\nwrites: src\nmemory: 2G\n---\nYou lay out panels.\n").unwrap();
    seed(dir.path());
    let vars: HashMap<String, String> = [
        ("HARNESS", "builtin".to_string()), ("WORKSPACE", path("")), ("SKILLS_DIR", path("skills")), ("OLLAMA_URL", ollama),
        ("DATABASE", path("saambha.sqlite3")), ("CONVERSATION_FILE", path("conversation")), ("BUILTIN_SESSION_DIR", path("sessions")),
        ("LOG_FILE", path("saambha.log")), ("PREFERENCES_FILE", path("preferences.json")), ("SUBTASKS_FILE", path("subtasks.json")),
        ("AGENTS_DIR", path("agents")), ("AGENT_REPOS", path("agent-repo")),
        ("CLAUDE_BIN", path("no-claude")), ("AGY_BIN", path("no-agy")), ("CODEX_BIN", path("no-codex")), // only the builtin harness to switch to
    ].into_iter().map(|(name, value)| (format!("SAAMBHA_{name}"), value)).collect();
    let settings = Settings::new(Path::new(env!("CARGO_MANIFEST_DIR")), dir.path(), |name| vars.get(name).cloned()).unwrap();
    let services = compose::services(&settings, false).unwrap();
    let server = Server::new(services.clone(), runtime.handle().clone(), &settings);

    static FIRST_RUN: std::sync::Once = std::sync::Once::new();
    FIRST_RUN.call_once(|| {
        let mut setup_settings = settings.clone();
        setup_settings.claude_bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fakes/setup-cli").to_string_lossy().into_owned();
        setup_settings.skills_dir = vec![dir.path().join("new-skills")];
        let setup = Server::new(compose::services(&setup_settings, false).unwrap(), runtime.handle().clone(), &setup_settings);
        check_first_run(&setup, dir.path());
        check_release(&server, dir.path());
    });
    let panel = Panel::new(server, Rc::default(), Saved::new(dir.path().join("conversations.json")), hosts(dir.path()), asks());
    let card: gtk::Widget = panel.widget().clone().upcast();
    let window = gtk::Window::builder().child(&card).build();
    let busy = Activity {
        working: vec![Work {
            conversation: "current".into(), // the conversation shown
            task: "Running skill spotify, then a few more things that make this line long".into(),
            steps: vec![
                Step { note: false, command: None, what: "skill volume".into(), done: true },
                Step { note: false, command: None, what: "bash: pactl list sinks | grep -A3 'Sink #' and a few more things that make this step long".into(), done: false },
            ],
        }],
        speaking: true,
        running: vec!["current".into(), "earlier".into()],
        ..Activity::default()
    };
    panel.show(Some(&busy));
    panel.focus();
    wait_for(|| all(&card, "choice").len() == 2, "the models to switch to");
    wait_for(|| panel.settled(), "the conversation to show");
    World { panel, card, services, busy, placed: Cell::default(), laid_out: Cell::default(), _window: window, _runtime: runtime, _dir: dir }
}

fn check_first_run(server: &Server, dir: &Path) {
    let skills = dir.join("new-skills");
    fn control<W: IsA<gtk::Widget>>(root: &gtk::Widget, named: &impl Fn(&W) -> bool) -> Option<W> {
        if let Ok(item) = root.clone().downcast::<W>() && named(&item) { return Some(item); }
        let mut child = root.first_child();
        while let Some(widget) = child {
            if let Some(found) = control(&widget, named) { return Some(found); }
            child = widget.next_sibling();
        }
        None
    }
    let run = |resume: bool| {
        glib::idle_add_local_once(move || {
            let window = gtk::Window::list_toplevels().into_iter().find(|w| w.downcast_ref::<gtk::Window>()
                .is_some_and(|w| w.title().as_deref() == Some("Set up Saambha"))).unwrap();
            let button = |name: &str| control(&window, &|b: &gtk::Button| b.label().as_deref() == Some(name)).unwrap();
            if !resume {
                assert_eq!(all(&window, "setup-card").len(), 5, "the welcome page names each step");
                button("Set up Saambha").emit_clicked();
                assert_eq!(all(&window, "setup-card").len(), 4);
                assert_eq!(all(&window, "setup-step").len(), 4);
                assert!(!button("Continue").is_sensitive());
                // Every card is shown, with no selection to make; each one's actions are its own.
                let card = |name: &str| all(&window, "setup-card").into_iter()
                    .find(|c| control(c, &|l: &gtk::Label| l.label() == name).is_some()).unwrap();
                let in_card = |name: &str, label: &str| control(&card(name), &|b: &gtk::Button| b.label().as_deref() == Some(label)).unwrap();
                assert!(control::<gtk::CheckButton>(&window.clone().upcast(), &|_| true).is_none(), "no selection checkboxes");
                for name in ["Codex CLI", "Antigravity CLI"] {
                    assert!(control(&card(name), &|b: &gtk::Button| b.label().as_deref() == Some("Install")).is_some(), "{name} offers Install");
                }
                let local = || in_card("Local model (Ollama)", "Test connection");
                wait_for(|| local().is_sensitive(), "model listing");
                local().emit_clicked();
                wait_for(|| button("Continue").is_sensitive(), "successful connection");
                let hosted = |label: &str| in_card("Claude Code", label);
                wait_for(|| hosted("Test connection").is_sensitive(), "hosted model listing");
                hosted("Sign in").emit_clicked();
                wait_for(|| hosted("Test connection").is_sensitive(), "provider login");
                assert!(button("Continue").is_sensitive(), "the local harness stays ready while the other signs in");
                hosted("Test connection").emit_clicked();
                wait_for(|| hosted("Make default").is_sensitive(), "both connections ready");
                hosted("Make default").emit_clicked();
                assert!(button("Continue").is_sensitive());
                button("Continue").emit_clicked();
                window.downcast::<gtk::Window>().unwrap().close();
            } else {
                assert_eq!(all(&window, "setup-step").len(), 4);
                assert!(all(&window, "setup-step")[1].has_css_class("current"));
                let pressed: Vec<bool> = all(&window, "setup-step").iter()
                    .map(|tab| tab.downcast_ref::<gtk::ToggleButton>().unwrap().is_active()).collect();
                assert_eq!(pressed, [false, true, false, false], "only the current step's tab is pressed");
                button("Skip voice").emit_clicked();
                button("Continue").emit_clicked();
                assert!(all(&window, "setup-step")[3].has_css_class("current"));
                // A tab goes straight to its step; Review isn't one.
                all(&window, "setup-step")[1].downcast_ref::<gtk::Button>().unwrap().emit_clicked();
                assert!(all(&window, "setup-step")[1].has_css_class("current"));
                button("Skip voice").emit_clicked();
                button("Continue").emit_clicked();
                button("Continue").emit_clicked();
                assert!(all(&window, "setup-step").iter().all(|tab| !tab.has_css_class("current")));
                assert!(control(&window, &|b: &gtk::Button| b.label().is_some_and(|l| l.starts_with("Edit"))).is_none());
                button("Finish").emit_clicked();
            }
        });
        saambha::ui::setup::first_run(server)
    };
    assert!(!run(false));
    assert!(dir.join("setup-draft.json").is_file());
    assert!(!dir.join("preferences.json").exists());
    assert!(run(true));
    assert!(!dir.join("setup-draft.json").exists());
    let saved = std::fs::read_to_string(dir.join("preferences.json")).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved["harness"], "claude");
    assert_eq!(saved["setup"].as_array().unwrap().len(), 2);
    assert_eq!(saved["advanced"]["skills_dir"], skills.display().to_string());
    assert!(skills.is_dir(), "finishing creates the skills folder");
}

/// The command of a step of the shown conversation's first reply.
pub(super) const TAKEN_COMMAND: &str = "playerctl --player=spotify \\\n  open spotify:playlist:37i9dQZF1DXcBWIGoYBM5M";

/// Writes [exchanges] (each as JSON: time, said, reply, details, session, automatic, steps, usage) into
/// a new database at [path], as any program in its schema could.
pub(super) fn seed_history(path: &Path, exchanges: &[String]) {
    drop(saambha::database::Database::open(path, &saambha::database::Tuning { busy: std::time::Duration::from_secs(5), cache_kib: 64 }).unwrap());
    let db = rusqlite::Connection::open(path).unwrap();
    for exchange in exchanges {
        let e: serde_json::Value = serde_json::from_str(exchange).unwrap();
        let text = |key: &str| e[key].as_str().unwrap_or_default().to_string();
        let time = e["time"].as_f64().unwrap();
        db.execute("INSERT INTO conversations(session, first_at, last_at) VALUES (?1, ?2, ?2) \
                    ON CONFLICT(session) DO UPDATE SET first_at = min(first_at, ?2), last_at = max(last_at, ?2)", rusqlite::params![text("session"), time]).unwrap();
        db.execute("INSERT INTO exchanges(conversation_id, asked_at, automatic, said, reply, details, steps_json, usage_json) \
                    VALUES ((SELECT id FROM conversations WHERE session = ?1), ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                   rusqlite::params![text("session"), time, e["automatic"].as_bool().unwrap_or(false), text("said"), text("reply"), text("details"),
                                     e.get("steps").unwrap_or(&json!([])).to_string(), e.get("usage").map(|usage| usage.to_string())]).unwrap();
    }
    db.execute_batch("UPDATE conversations SET first_answered = (SELECT reply <> '' OR details <> '' FROM exchanges \
                      WHERE conversation_id = conversations.id ORDER BY id LIMIT 1)").unwrap();
}

/// Has the task [name], in the database at [path], have run in [sessions], in place of those it ran in.
pub(super) fn seed_runs(path: &Path, name: &str, sessions: impl IntoIterator<Item = impl AsRef<str>>) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute("DELETE FROM task_runs WHERE task_name = ?1", [name]).unwrap();
    for (at, session) in sessions.into_iter().enumerate() {
        db.execute("INSERT INTO task_runs(task_name, session, created_at) VALUES (?1, ?2, ?3)", rusqlite::params![name, session.as_ref(), at as f64]).unwrap();
    }
}

fn check_release(server: &Server, dir: &Path) {
    let state = Rc::<saambha::ui::panel::PanelState>::default();
    let app = gtk::Application::default();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let closed = Rc::new(Cell::new(false));
    let window = saambha::ui::chat_window::ChatWindow::new(&app, Saved::new(dir.join("window.json")),
        glib::clone!(#[strong] closed, move || closed.set(true)));
    // COST-5: a component's callbacks must not keep its conversation or controls alive.
    for cycle in 0..4 {
        let panel = Panel::new(server.clone(), state.clone(), Saved::new(dir.join("conversations.json")), hosts(dir), asks());
        panel.show(None);
        wait_for(|| panel.settled(), "the conversation to show");
        let input = first_of::<gtk::TextView>(panel.widget().upcast_ref()).unwrap().buffer();
        let changed = glib::subclass::SignalId::lookup("changed", gtk::TextBuffer::static_type()).unwrap();
        if cycle == 0 {
            input.set_text("still typing");
        }
        assert_eq!(input.text(&input.start_iter(), &input.end_iter(), false), "still typing");
        assert!(!all(panel.widget().upcast_ref(), "placeholder")[0].get_visible());
        let card = panel.widget().downgrade();
        let checks: Vec<_> = all(panel.widget().upcast_ref(), "ui-done").iter().map(|w| w.downgrade()).collect();
        assert!(!checks.is_empty());
        if cycle > 0 {
            panel.set_windowed(true);
            window.show(panel.widget());
            panel.take_keyboard();
            wait_for(|| panel.widget().width() > 0, "the chat window to open");
            let native = panel.widget().root().unwrap().downcast::<gtk::Window>().unwrap();
            assert!(native.renderer().unwrap().is::<gtk::gsk::CairoRenderer>());
            assert!(!native.is_fullscreen());
            if cycle == 1 {
                native.set_default_size(910, 710);
                window.keep_now();
                native.fullscreen();
            } else {
                assert_eq!(native.default_size(), (910, 710));
                if cycle == 2 { native.maximize(); }
            }
            let surface = native.surface().unwrap().downgrade();
            button(panel.widget().upcast_ref(), "Close the window").and_downcast::<gtk::Button>().unwrap().emit_clicked();
            assert!(closed.take());
            window.hide();
            let released = native.downgrade();
            drop(native);
            wait_for(|| released.upgrade().is_none(), "the chat window to be released");
            wait_for(|| surface.upgrade().is_none(), "the closed window’s surface to be released");
            panel.set_windowed(false);
            panel.widget().set_visible(false);
        }
        let footer = find(panel.widget().upcast_ref(), "footer").unwrap().downgrade();
        let popup = find(panel.widget().upcast_ref(), "models").unwrap().downgrade();
        drop(panel);
        wait_for(|| card.upgrade().is_none() && checks.iter().all(|w| w.upgrade().is_none()), "the chat to be released");
        assert!(footer.upgrade().is_none());
        assert!(popup.upgrade().is_none());
        assert!(!glib::signal::signal_has_handler_pending(&input, changed, None, true));
    }
}

/// COST-6: switch while the previous chat's older page is queued, then request the next chat's
/// older page before the blocking pool can finish either read.
pub(super) fn switching_during_read() {
    let dir = tempfile::tempdir().unwrap();
    let settings = Settings::new(dir.path(), dir.path(), |_| None).unwrap();
    let size = saambha::settings::HISTORY_PAGE;
    let exchanges = ["first", "second"].into_iter().flat_map(|session| (0..=size).map(move |i| {
        json!({"session": session, "time": i + 1, "said": format!("{session} {i}"), "reply": "ok"}).to_string()
    })).collect::<Vec<_>>();
    seed_history(&settings.database, &exchanges);
    let runtime = tokio::runtime::Builder::new_current_thread().max_blocking_threads(1).enable_all().build().unwrap();
    let server = Server::new(compose::services(&settings, false).unwrap(), runtime.handle().clone(), &settings);
    let panel = Panel::new(server.clone(), Rc::default(), Saved::new(dir.path().join("listing")), hosts(dir.path()), asks());
    let card = panel.widget().upcast_ref();
    server.resume("first");
    panel.show(None);
    wait_for(|| panel.settled(), "first chat");
    let chat = find(card, "chat").unwrap();
    let scroller = chat.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
    let old = chat.downgrade();
    drop(chat);
    let drain = || while glib::MainContext::default().iteration(false) {};
    let older = || {
        scroller.emit_by_name::<()>("edge-reached", &[&gtk::PositionType::Top]);
        drain();
    };
    let request_page = || {
        wait_for(|| {
            older();
            all(card, "said").len() == size
        }, "the held page to build");
        older();
    };
    let block = || {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        runtime.spawn_blocking(move || wait.recv());
        release
    };
    // Queue the view between the two barriers, and both page reads behind the second.
    let view = block();
    server.resume("second");
    panel.show(None);
    drain();
    let reads = block();
    request_page();
    drop(view);
    wait_for(|| panel.settled() && old.upgrade().is_none(), "first chat released");
    request_page();
    drop(reads);
    wait_for(|| all(card, "said").len() > size, "second chat's older page");
}
