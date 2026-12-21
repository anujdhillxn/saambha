//! The chat panel as GTK lays it out with the real stylesheet, with something in every part (a
//! conversation with details, the conversations list, a status line, a device asking to pair, the
//! models to switch to), checked for what a person would notice: things overlapping or poking out of what
//! holds them, text cut off, a header's items off its centre line or unevenly spaced (by what they draw),
//! content off the edge everything else starts on, and a size other than the one its placement assumes.
//!
//! It needs a display (CI runs it under xvfb-run) and GTK's main thread, so it's a program of its own:
//!     cargo test --test ui

use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use axum::Json;
use gtk::prelude::*;
use gtk::{gdk, glib, graphene};
use saambha::compose;
use saambha::settings::Settings;
use saambha::status::{Activity, Step, Watching, Work};
use saambha::ui::panel::{Panel, ToastAction};
use saambha::ui::saved::Saved;
use saambha::ui::server::Server;
use saambha::ui::theme;
use serde_json::json;

/// Less than this apart is the same place: layouts land on whole pixels, glyph boxes on halves.
const EPSILON: f32 = 0.5;

struct World {
    panel: Rc<Panel>,
    card: gtk::Widget,
    /// The size its placement assumes, and the size it's laid out at.
    placed: Cell<(i32, i32)>,
    laid_out: Cell<(i32, i32)>,
    /// What it shows as going on.
    busy: Activity,
    _window: gtk::Window,
    _runtime: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

type Check = fn(&World) -> Result<(), String>;

/// The exchanges in the long conversation.
const LONG: u32 = 200; // past the 3 pages of 30 the chat holds at a time

fn main() {
    gtk::init().expect("a display: where there's none, run under xvfb-run");
    theme::apply(&gdk::Display::default().expect("a display"));
    dropdown_selection_is_gray();
    let world = world();
    let checks: [(&str, Check); 29] = [
        ("the_conversation_keeps_its_width", the_conversation_keeps_its_width),
        ("the_panel_is_the_size_its_placement_assumes", the_panel_is_the_size_its_placement_assumes),
        ("nothing_overlaps_pokes_out_or_is_cut_off", nothing_overlaps_pokes_out_or_is_cut_off),
        ("each_headers_items_share_its_centre_line", each_headers_items_share_its_centre_line),
        ("each_headers_items_are_evenly_spaced", each_headers_items_are_evenly_spaced),
        ("content_starts_on_the_edge", content_starts_on_the_edge),
        ("the_header_spans_the_card_above_the_sidebar_and_conversation", the_header_spans_the_card_above_the_sidebar_and_conversation),
        ("the_rail_picks_the_sidebars_section", the_rail_picks_the_sidebars_section),
        ("settings_lists_its_pages_and_shows_the_picked_one", settings_lists_its_pages_and_shows_the_picked_one),
        ("in_the_window_the_header_is_its_title_bar", in_the_window_the_header_is_its_title_bar),
        ("the_models_pop_up_over_the_panel", the_models_pop_up_over_the_panel),
        ("the_header_names_the_conversation", the_header_names_the_conversation),
        ("the_steps_show_as_they_run_then_fold_away", the_steps_show_as_they_run_then_fold_away),
        ("thinking_indicator_shows_while_working_without_active_step", thinking_indicator_shows_while_working_without_active_step),
        ("running_conversations_are_marked_on_the_right", running_conversations_are_marked_on_the_right),
        ("stop_shows_only_in_the_commands_conversation", stop_shows_only_in_the_commands_conversation),
        ("watched_commands_show_with_per_watch_stop_without_main_stop", watched_commands_show_with_per_watch_stop_without_main_stop),
        ("activity_waits_for_conversation_switch", activity_waits_for_conversation_switch),
        ("send_stop_and_pause_are_one_size", send_stop_and_pause_are_one_size),
        ("messages_can_be_copied", messages_can_be_copied),
        ("the_auto_compact_mark_is_dragged_along_the_context_bar", the_auto_compact_mark_is_dragged_along_the_context_bar),
        ("a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up", a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up),
        ("a_new_reply_after_many_steps_scrolls_to_the_end", a_new_reply_after_many_steps_scrolls_to_the_end),
        ("new_messages_append_in_place_and_scroll_to_the_end", new_messages_append_in_place_and_scroll_to_the_end),
        ("toast_overlay_shows_replaces_and_dismisses", toast_overlay_shows_replaces_and_dismisses),
        ("pin_and_unpin_conversations", pin_and_unpin_conversations),
        ("delete_conversation_with_undo_and_commit", delete_conversation_with_undo_and_commit),
        ("a_rows_menu_pins_and_deletes_its_conversation", a_rows_menu_pins_and_deletes_its_conversation),
        ("task_view_shows_linked_runs_and_opens_a_run_conversation", task_view_shows_linked_runs_and_opens_a_run_conversation),
    ];
    let mut failed = 0;
    for (name, check) in checks {
        // Each in the panel's two widths: with the conversations listed and without.
        for listed in [true, false] {
            show_listing(&world, listed);
            match check(&world) {
                Ok(()) => println!("ok     {name} (conversations {})", if listed { "listed" } else { "put away" }),
                Err(why) => {
                    failed += 1;
                    println!("FAILED {name} (conversations {}):\n{why}", if listed { "listed" } else { "put away" });
                }
            }
        }
    }
    println!("\nui: {failed} failed");
    std::process::exit(i32::from(failed > 0));
}

/// The panel of a server with a local model (for the context count and model list), a history of two
/// conversations, and a fake Ollama with two models made for Saambha.
fn world() -> World {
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
             &json!({"type": "text", "text": "Merge joins the branches with a merge commit.\n\nRebase replays your commits on top of the other branch."}).to_string(), "earlier"),
        json!({"time": 1_796_100_000.0, "said": "play some music", "reply": "Playing Starboy.", "session": "current",
               "steps": ["skill spotify", "bash: playerctl --player=spotify open spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"],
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
    seed_history(&dir.path().join("history.sqlite3"), &history);
    std::fs::write(dir.path().join("conversation"), "current").unwrap();
    // a task that has run twice, with a long name, to list in the sidebar too
    std::fs::create_dir_all(dir.path().join("tasks")).unwrap();
    std::fs::write(dir.path().join("tasks/a-task-with-a-rather-long-name.session"), "task-run-1\ntask-run-2\n").unwrap();
    std::fs::create_dir_all(dir.path().join("agents")).unwrap();
    std::fs::write(dir.path().join("agents/tasks.json"), json!({"agent-task": {"agent": "saambha-code", "parent": "current", "repo": "/repo",
        "rev": "abc", "workspace": {"dir": "/agents/saambha-code/tasks/agent-task", "base": "abc", "writes": [":(top)desktop"]}}}).to_string()).unwrap();
    std::fs::write(dir.path().join("subtasks.json"), json!({"plain-subtask": "current"}).to_string()).unwrap();
    let vars: HashMap<String, String> = [
        ("HARNESS", "builtin".to_string()), ("WORKSPACE", path("")), ("SKILLS_DIR", path("skills")), ("OLLAMA_URL", ollama),
        ("HISTORY_DATABASE", path("history.sqlite3")), ("CONVERSATION_FILE", path("conversation")), ("BUILTIN_SESSION_DIR", path("sessions")),
        ("DEVICES_FILE", path("devices.json")), ("LOG_FILE", path("saambha.log")), ("PREFERENCES_FILE", path("preferences.json")), ("SUBTASKS_FILE", path("subtasks.json")),
        ("TASKS_DIR", path("tasks")), ("AGENTS_DIR", path("agents")), ("TASK_TIMERS", "saambha-ui-test-no-such-timer-".to_string()),
        ("CLAUDE_BIN", path("no-claude")), ("AGY_BIN", path("no-agy")), ("CODEX_BIN", path("no-codex")), // only the builtin harness to switch to
    ].into_iter().map(|(name, value)| (format!("SAAMBHA_{name}"), value)).collect();
    let settings = Settings::new(Path::new(env!("CARGO_MANIFEST_DIR")), dir.path(), |name| vars.get(name).cloned()).unwrap();
    let server = Server::new(compose::services(&settings).unwrap(), runtime.handle().clone(), &settings);

    let mut setup_settings = settings.clone();
    setup_settings.claude_bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fakes/setup-cli").to_string_lossy().into_owned();
    setup_settings.skills_dir = vec![dir.path().join("new-skills")];
    let setup = Server::new(compose::services(&setup_settings).unwrap(), runtime.handle().clone(), &setup_settings);
    check_first_run(&setup, dir.path());
    let panel = Panel::new(server, Saved::new(dir.path().join("conversations.json")), || {}, || {}, || {}, || {});
    let card: gtk::Widget = panel.widget().clone().upcast();
    let window = gtk::Window::builder().child(&card).build();
    let busy = Activity {
        working: vec![Work {
            conversation: "current".into(), // the conversation shown
            task: "Running skill spotify, then a few more things that make this line long".into(),
            steps: vec![
                Step { what: "skill volume".into(), done: true },
                Step { what: "bash: pactl list sinks | grep -A3 'Sink #' and a few more things that make this step long".into(), done: false },
            ],
        }],
        speaking: true,
        pairing: Some("Pixel Watch 4 (192.168.0.12)".into()),
        running: vec!["current".into(), "earlier".into()],
        ..Activity::default()
    };
    panel.show(Some(&busy));
    panel.focus();
    wait_for(|| all(&card, "choice").len() == 2, "the models to switch to");
    wait_for(|| panel.settled(), "the conversation to show");
    World { panel, card, busy, placed: Cell::default(), laid_out: Cell::default(), _window: window, _runtime: runtime, _dir: dir }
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

/// Runs the main loop until [done], at most a few seconds.
fn wait_for(done: impl Fn() -> bool, what: &str) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "{what} never came");
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Scrolls the chat up till all its exchanges are built.
fn scroll_to_the_top(world: &World) {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let adjustment = find(&main_widget(world), "chat").unwrap().ancestor(gtk::ScrolledWindow::static_type()).unwrap()
        .downcast::<gtk::ScrolledWindow>().unwrap().vadjustment();
    loop {
        let rows = shown_children(&find(&main_widget(world), "chat").unwrap()).len();
        adjustment.set_value(adjustment.lower() + 1.0); // off the top, so going to it reaches it again
        adjustment.set_value(adjustment.lower());
        while glib::MainContext::default().iteration(false) {}
        show_listing(world, listed);
        if shown_children(&find(&main_widget(world), "chat").unwrap()).len() == rows {
            break;
        }
    }
}

/// Puts the conversations list away or brings it back, as its button does, and lays the panel out as
/// the stage does: at the size its placement asks for, measured while it's still put away.
fn show_listing(world: &World, listed: bool) {
    let toggle = find(&world.card, "header").and_then(|bar| bar.first_child()).filter(|b| b.has_css_class("icon")).unwrap();
    if find(&world.card, "sidebar").unwrap().get_visible() != listed {
        toggle.downcast::<gtk::Button>().unwrap().emit_clicked();
    }
    world.card.set_visible(false);
    world.placed.set(world.panel.fit(1048));
    world.card.set_visible(true);
    // A gtk::Fixed (the stage) gives its child its natural size.
    let (_, width, _, _) = world.card.measure(gtk::Orientation::Horizontal, -1);
    let (_, height, _, _) = world.card.measure(gtk::Orientation::Vertical, width);
    world.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
    world.laid_out.set((width, height));
}

// The checks

fn the_panel_is_the_size_its_placement_assumes(world: &World) -> Result<(), String> {
    let ((width, height), (actual_width, actual_height)) = (world.placed.get(), world.laid_out.get());
    if (actual_width, actual_height) != (width, height) {
        return Err(format!("  placed as {width}x{height}, but laid out {actual_width}x{actual_height}"));
    }
    Ok(())
}

fn nothing_overlaps_pokes_out_or_is_cut_off(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    walk(&world.card, &world.card, &mut problems);
    report(problems)
}

fn each_headers_items_share_its_centre_line(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    for bar in all(&world.card, "bar") {
        let bar_box = bounds(&bar, &world.card);
        let middle = bar_box.y() + bar_box.height() / 2.0;
        for item in shown_children(&bar) {
            let item_box = bounds(&item, &world.card);
            let centre = item_box.y() + item_box.height() / 2.0;
            if (centre - middle).abs() > EPSILON {
                problems.push(format!("{} is centred at {centre}, its header at {middle}", name(&item)));
            }
        }
    }
    report(problems)
}

fn each_headers_items_are_evenly_spaced(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let gap = 2.0 * theme::ICON_PAD as f32;
    for bar in all(&world.card, "bar") {
        let items: Vec<(String, graphene::Rect)> = shown_children(&bar).iter().map(|item| (name(item), drawn(item, &world.card))).collect();
        for pair in items.windows(2) {
            let ((a, a_box), (b, b_box)) = (&pair[0], &pair[1]);
            let apart = b_box.x() - (a_box.x() + a_box.width());
            if (apart - gap).abs() > EPSILON {
                problems.push(format!("{a} and {b} are {apart} apart, not {gap}"));
            }
        }
    }
    report(problems)
}

fn content_starts_on_the_edge(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let edge = theme::EDGE as f32;
    let main = main_side(world);
    let (left, right) = (main.x() + edge, main.x() + main.width() - edge);
    let header = find(&world.card, "header").unwrap();
    let glyphs: Vec<graphene::Rect> = shown_children(&header).iter().filter(|i| i.has_css_class("icon"))
        .map(|button| bounds(&button.first_child().unwrap(), &world.card)).collect();
    let mut on = |what: &str, at: f32, edge: f32| {
        if (at - edge).abs() > EPSILON {
            problems.push(format!("{what} is at {at}, the edge at {edge}"));
        }
    };
    // the header spans the card (CHAT-6): its sidebar toggle aligns with the rail's icons, its last icon sits on the right edge
    let inside = inside_the_border(world);
    on("the header's first icon", glyphs.first().unwrap().x(), inside.x() + (theme::SPACE_S + theme::ICON_PAD) as f32);
    on("the header's last icon", glyphs.last().unwrap().x() + glyphs.last().unwrap().width(), inside.x() + inside.width() - edge);
    for bubble in all(&world.card, "reply").into_iter().chain(all(&world.card, "when").into_iter().filter(|w| w.parent().is_some_and(|p| p.has_css_class("chat")))) {
        on(&format!("{} (from the left)", name(&bubble)), bounds(&bubble, &world.card).x(), left);
    }
    for bubble in all(&world.card, "said").into_iter().filter(|b| shown_in(b, &world.card)) {
        let at = bounds(&bubble, &world.card);
        on(&format!("{} (from the right)", name(&bubble)), at.x() + at.width(), right);
    }
    let entry = bounds(&find(&world.card, "field").unwrap(), &world.card);
    on("the text box", entry.x(), left);
    let last = all(&world.card, "action").into_iter().filter(|b| shown_in(b, &world.card)).last().unwrap();
    let last = bounds(&last, &world.card);
    on("the last of Send, Stop and Pause", last.x() + last.width(), right);
    let meta = bounds(&find(&world.card, "meta").unwrap().parent().unwrap(), &world.card);
    on("the context count and model", meta.x() + meta.width(), right);
    let pairing = bounds(&find(&world.card, "pairing").unwrap(), &world.card);
    on("the pairing request (left)", pairing.x(), left);
    on("the pairing request (right)", pairing.x() + pairing.width(), right);
    if let Some(sidebar) = find(&world.card, "sidebar").filter(|s| s.get_visible()) {
        let side = bounds(&sidebar, &world.card);
        let title = bounds(&all(&sidebar, "sidebar-title").into_iter().find(|t| shown_in(t, &sidebar)).unwrap(), &world.card);
        on("the conversations' title", title.x(), side.x() + edge);
        let names = first_of::<gtk::ListBox>(&sidebar).unwrap();
        let mut row = names.first_child();
        while let Some(this) = row {
            let label = first_of::<gtk::Label>(&this).unwrap();
            // a subtask nested under the conversation that started it
            let nest = if find(&this, "nested").is_some() { theme::NEST as f32 } else { 0.0 };
            on(&format!("the conversation {:?}", label.label()), bounds(&label, &world.card).x(), side.x() + edge + nest);
            row = this.next_sibling();
        }
    }
    report(problems)
}

fn the_conversation_keeps_its_width(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let card = bounds(&world.card, &world.card);
    let sidebar = find(&world.card, "sidebar").filter(|s| s.get_visible()).map_or(0.0, |s| bounds(&s, &world.card).width());
    let rail = bounds(&find(&world.card, "rail").unwrap(), &world.card).width();
    let conversation = card.width() - rail - sidebar;
    if (rail - theme::RAIL_WIDTH as f32).abs() > EPSILON {
        problems.push(format!("the rail is {rail} wide, not {}", theme::RAIL_WIDTH));
    }
    if sidebar > 0.0 && (sidebar - theme::SIDEBAR_WIDTH as f32).abs() > EPSILON {
        problems.push(format!("the sidebar is {sidebar} wide, not {}", theme::SIDEBAR_WIDTH));
    }
    if (conversation - theme::CONVERSATION_WIDTH as f32).abs() > EPSILON {
        problems.push(format!("the conversation is {conversation} wide, not {}", theme::CONVERSATION_WIDTH));
    }
    report(problems)
}

fn the_header_spans_the_card_above_the_sidebar_and_conversation(world: &World) -> Result<(), String> {
    // CHAT-6: the header spans the card on top, the sidebar and the conversation below it
    let mut problems = Vec::new();
    let card = inside_the_border(world);
    let header_widget = find(&world.card, "header").unwrap();
    let header = bounds(&header_widget, &world.card);
    if (header.height() - theme::BAR as f32).abs() > EPSILON {
        problems.push(format!("the header is {} tall, not {}", header.height(), theme::BAR));
    }
    if (header.x() - card.x()).abs() > EPSILON || (header.width() - card.width()).abs() > EPSILON || (header.y() - card.y()).abs() > EPSILON {
        problems.push(format!("the header is at {}, {} wide, not across the card's top, {} wide", header.x(), header.width(), card.width()));
    }
    let below = header.y() + header.height() + theme::HAIRLINE as f32; // the hairline between
    // CHAT-10: the rail on the card's left, then the sidebar
    let rail_widget = find(&world.card, "rail").unwrap();
    let rail = bounds(&rail_widget, &world.card);
    if (rail.x() - card.x()).abs() > EPSILON {
        problems.push(format!("the rail starts at {}, not the card's left", rail.x()));
    }
    // CHAT-6, CHAT-10: the sidebar toggle aligns horizontally with the rail's buttons and has the same vertical gap to Conversations as between consecutive rail buttons
    let toggle = bounds(&header_widget.first_child().unwrap(), &world.card);
    let rail_buttons: Vec<graphene::Rect> = shown_children(&rail_widget).iter().map(|b| bounds(b, &world.card)).collect();
    let toggle_cx = toggle.x() + toggle.width() / 2.0;
    for (i, button) in rail_buttons.iter().enumerate() {
        let cx = button.x() + button.width() / 2.0;
        if (cx - toggle_cx).abs() > EPSILON {
            problems.push(format!("rail button {i} is centred at x {cx}, the sidebar toggle at {toggle_cx}"));
        }
    }
    let toggle_gap = rail_buttons[0].y() - (toggle.y() + toggle.height());
    if (toggle_gap - theme::RAIL_GAP as f32).abs() > EPSILON {
        problems.push(format!("gap from sidebar toggle to Conversations is {toggle_gap}, not {}", theme::RAIL_GAP));
    }
    for (i, pair) in rail_buttons[..3].windows(2).enumerate() {
        let gap = pair[1].y() - (pair[0].y() + pair[0].height());
        if (gap - toggle_gap).abs() > EPSILON {
            problems.push(format!("gap between rail buttons {i} and {} is {gap}, not {toggle_gap}", i + 1));
        }
    }
    let (logs, gear) = (rail_buttons[3], rail_buttons[4]);
    let gap = gear.y() - (logs.y() + logs.height());
    if (gap - toggle_gap).abs() > EPSILON {
        problems.push(format!("gap between Logs and Settings is {gap}, not {toggle_gap}"));
    }
    let mut sides = vec![("the conversation", main_side(world)), ("the rail", rail)];
    let sidebar = find(&world.card, "sidebar").unwrap();
    if sidebar.get_visible() {
        let side = bounds(&sidebar, &world.card);
        if (side.x() - (rail.x() + rail.width())).abs() > EPSILON {
            problems.push(format!("the sidebar starts at {}, not right after the rail", side.x()));
        }
        sides.push(("the sidebar", side));
    }
    for (what, side) in sides {
        if (side.y() - below).abs() > EPSILON {
            problems.push(format!("{what} starts at {}, not right below the header at {below}", side.y()));
        }
    }
    report(problems)
}

/// CHAT-24: sample the empty space at the centre of each row, away from the label and check.
fn dropdown_selection_is_gray() {
    use gtk::cairo::{Context, Format, ImageSurface};
    let picker = gtk::DropDown::from_strings(&["low", "high"]);
    let window = gtk::Window::builder().child(&picker).default_width(theme::CONVERSATION_WIDTH).build();
    window.present();
    let popover = first_of::<gtk::Popover>(picker.upcast_ref()).unwrap();
    popover.popup();
    let list = first_of::<gtk::ListView>(popover.upcast_ref()).unwrap();
    wait_for(|| shown_children(list.upcast_ref()).len() == 2, "two dropdown rows");
    let rows = shown_children(list.upcast_ref());
    for (row, expected) in rows.iter().zip([theme::CONTROL_HOVER, theme::SURFACE_DEEP]) {
        let (width, height) = (row.width() as f64, row.height() as f64);
        let snapshot = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(row)).snapshot(&snapshot, width, height);
        let mut pixel = ImageSurface::create(Format::ARgb32, 1, 1).unwrap();
        let cr = Context::new(&pixel).unwrap();
        cr.translate(-width / 2., -height / 2.);
        snapshot.to_node().unwrap().draw(&cr);
        drop(cr);
        let gray = (expected.red * 255.).round() as u8;
        assert_eq!(&pixel.data().unwrap()[..3], &[gray; 3]);
    }
    window.close();
}

/// CHAT-11, AGENT-4: the same controls in the conversation menu and Settings → Harnesses.
fn check_picks(root: &gtk::Widget) -> Result<(), String> {
    let segments = find(root, "harness-segments").ok_or("  missing harness segments")?;
    let segment = first_of::<gtk::ToggleButton>(&segments).ok_or("  missing harness toggle")?;
    if !segment.is_active() || segment.label().as_deref() != Some("builtin") {
        return Err("  builtin isn't the active harness segment".into());
    }
    let rows = all(root, "choice");
    let choices: Vec<_> = rows.iter().map(|row| first_of::<gtk::Label>(row).unwrap().label().to_string()).collect();
    if choices != ["gemma4:e4b", "gemma4:12b-it-qat"] {
        return Err(format!("  the model list offers {choices:?}"));
    }
    for (index, row) in rows.iter().enumerate() {
        if first_of::<gtk::Label>(row).unwrap().xalign() != 0.0 {
            return Err(format!("  the choice {:?} isn't on the left", choices[index]));
        }
        if row.downcast_ref::<gtk::ToggleButton>().map(|b| b.is_active()) != Some(index == 0) {
            return Err(format!("  wrong selected state for {:?}", choices[index]));
        }
    }
    Ok(())
}

fn the_models_pop_up_over_the_panel(world: &World) -> Result<(), String> {
    let model = find(&world.card, "model").unwrap();
    let popup = first_of::<gtk::Popover>(&model).ok_or("  the models aren't in a popup on the model button")?;
    check_picks(popup.upcast_ref())?;
    if let Some(off) = all(popup.upcast_ref(), "heading").iter().find(|h| h.halign() != gtk::Align::Center) {
        return Err(format!("  the heading {:?} isn't centred", off.downcast_ref::<gtk::Label>().unwrap().label()));
    }
    let Some(slider) = first_of::<gtk::Scale>(popup.upcast_ref()) else { return Err("  there's no effort slider".into()) };
    if (slider.adjustment().upper(), slider.value()) != (3.0, 0.0) {
        return Err(format!("  the effort slider runs to {} and is at {}, not 4 efforts at \"off\"", slider.adjustment().upper(), slider.value()));
    }
    // Nothing of it in the panel: the card is the size it was placed at whether it's open or not.
    let (_, natural, _, _) = world.card.measure(gtk::Orientation::Horizontal, -1);
    if natural != world.placed.get().0 {
        return Err(format!("  the card asks for {natural} wide with the models in it"));
    }
    Ok(())
}

// Walking the widgets

fn the_header_names_the_conversation(world: &World) -> Result<(), String> {
    let title = find(&find(&world.card, "header").unwrap(), "title").unwrap().downcast::<gtk::Label>().unwrap().label();
    if title != "play some music" {
        return Err(format!("  the header says {title:?}, not the current conversation's \"play some music\""));
    }
    Ok(())
}

/// CHAT-10: the rail's buttons, top to bottom, open the sidebar on their section, the active one leaves
/// it open, and only the header's toggle closes it, opening it again on the section last shown; Logs,
/// above Settings, changes neither.
fn the_rail_picks_the_sidebars_section(world: &World) -> Result<(), String> {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let mut problems = Vec::new();
    let rail = find(&world.card, "rail").unwrap();
    let buttons = shown_children(&rail);
    let names: Vec<String> = buttons.iter().filter_map(|b| b.tooltip_text()).map(|t| t.split(':').next().unwrap().to_string()).collect();
    if names != ["Conversations", "Tasks", "Agents", "Logs", "Settings"] {
        problems.push(format!("the rail has {names:?}"));
    }
    let tops: Vec<f32> = buttons.iter().map(|b| bounds(b, &world.card).y()).collect();
    if !tops.is_sorted() {
        problems.push(format!("the rail's buttons aren't top to bottom: {tops:?}"));
    }
    let header = bounds(&find(&world.card, "header").unwrap(), &world.card);
    if tops.first().is_some_and(|top| *top < header.y() + header.height()) {
        problems.push("the rail's buttons aren't below the header".to_string());
    }
    let state = || {
        let open = find(&world.card, "sidebar").unwrap().get_visible();
        let title = all(&world.card, "sidebar-title").into_iter().find(|t| shown_in(t, &world.card))
            .and_then(|t| t.downcast::<gtk::Label>().ok()).map(|t| t.label().to_string());
        let on: Vec<usize> = buttons.iter().enumerate().filter(|(_, b)| b.has_css_class("on")).map(|(i, _)| i).collect();
        (open, if open { title } else { None }, on)
    };
    let click = |widget: &gtk::Widget| {
        widget.clone().downcast::<gtk::Button>().unwrap().emit_clicked();
        show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
    };
    let section = |i: usize, name: &str| (true, Some(name.to_string()), vec![i]);
    show_listing(world, false);
    let header_toggle = find(&world.card, "header").and_then(|bar| bar.first_child()).unwrap();
    for (what, clicked, expected) in [
        ("Tasks", &buttons[1], section(1, "Tasks")),
        ("Agents", &buttons[2], section(2, "Agents")),
        ("Agents again", &buttons[2], section(2, "Agents")),
        ("the header's toggle", &header_toggle, (false, None, vec![])),
        ("the header's toggle again", &header_toggle, section(2, "Agents")),
        ("Logs", &buttons[3], section(2, "Agents")),
        ("Settings", &buttons[4], section(4, "Settings")),
        ("Conversations", &buttons[0], section(0, "Conversations")),
    ] {
        click(clicked);
        if state() != expected {
            problems.push(format!("after clicking {what}, the sidebar is {:?}, not {expected:?}", state()));
        }
    }
    show_listing(world, listed);
    report(problems)
}

/// CHAT-21 through CHAT-23: the pages replace the conversation, with their controls on its left edge.
fn settings_lists_its_pages_and_shows_the_picked_one(world: &World) -> Result<(), String> {
    fn labels(widget: &gtk::Widget, found: &mut Vec<String>) {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() && widget.get_visible() { found.push(label.label().to_string()); }
        let mut child = widget.first_child();
        while let Some(c) = child { labels(&c, found); child = c.next_sibling(); }
    }
    fn buttons(widget: &gtk::Widget) -> usize {
        let mut n = usize::from(widget.is::<gtk::Button>());
        let mut child = widget.first_child();
        while let Some(c) = child { n += buttons(&c); child = c.next_sibling(); }
        n
    }
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let mut problems = Vec::new();
    let rail = shown_children(&find(&world.card, "rail").unwrap());
    rail[4].clone().downcast::<gtk::Button>().unwrap().emit_clicked();
    show_listing(world, true);
    let sidebar = find(&world.card, "sidebar").unwrap();
    let list = find(&sidebar, "settings-list").unwrap();
    let rows: Vec<gtk::ListBoxRow> = {
        let mut rows = Vec::new();
        let mut child = list.first_child();
        while let Some(c) = child { if let Ok(row) = c.clone().downcast::<gtk::ListBoxRow>() { rows.push(row); } child = c.next_sibling(); }
        rows
    };
    let names: Vec<String> = rows.iter().map(|r| { let mut l = Vec::new(); labels(r.upcast_ref(), &mut l); l.join("") }).collect();
    if names != ["Harnesses", "Voice", "Desktop", "Advanced", "About"] {
        problems.push(format!("the Settings sidebar lists {names:?}"));
    }
    if buttons(&list) > 0 {
        problems.push("the Settings sidebar has buttons in its list".to_string());
    }
    let view = find(&world.card, "settings-view").unwrap();
    let shown = || { let mut l = Vec::new(); labels(&view, &mut l); l };
    if !shown_in(&view, &world.card) || shown().is_empty() {
        problems.push(format!("opening Settings shows {:?} in place of the conversation", shown()));
    }
    for (row, expected) in rows.iter().zip([
        &["Harnesses", "Model", "Effort"][..],
        &["Voice", "Microphone", "Speaker", "Speaking voice"],
        &["Start on login", "Voice shortcut"],
        &["Skills directory", "Agent timeout (seconds)", "Claude models", "Codex models"],
        &["About", "Copy version", concat!("Saambha ", env!("CARGO_PKG_VERSION"))],
    ]) {
        if row.index() == 2 {
            list.downcast_ref::<gtk::ListBox>().unwrap().select_row(Some(row));
        } else {
            row.emit_activate();
        }
        wait_for(|| expected.iter().all(|name| shown().iter().any(|s| s == name)), "settings fields");
        if row.index() == 0 {
            check_picks(&view)?;
            if first_of::<gtk::Switch>(&view).is_some() || shown().iter().any(|s| matches!(s.as_str(), "Harness" | "Codex CLI" | "Claude Code" | "Antigravity CLI" | "Local model (Ollama)")) {
                problems.push(format!("Harnesses has a Harness label, per-harness rows or switches: {:?}", shown()));
            }
        }
        let title = names[row.index() as usize].as_str();
        if all(&view, "settings-title").len() != 1 || shown().iter().filter(|s| *s == title).count() != 1 {
            problems.push(format!("{title} doesn't show its one title once: {:?}", shown()));
        }
        if names[row.index() as usize] == "Advanced" {
            let entry = find(&view, "agent-timeout").unwrap().downcast::<gtk::Entry>().unwrap();
            let path = world._dir.path().join("preferences.json");
            let saved = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
            let models = find(&view, "claude-models").unwrap().downcast::<gtk::Entry>().unwrap();
            models.grab_focus();
            models.set_text("opus, haiku");
            entry.grab_focus();
            if saved()["advanced"]["claude_models"] != "opus, haiku" { problems.push("leaving the Claude models field did not save it".into()); }
            entry.set_text("901");
            entry.emit_activate();
            if saved()["advanced"]["agent_timeout"] != 901 { problems.push("timeout was not saved".into()); }
            entry.set_text("0");
            entry.emit_activate();
            if saved()["advanced"]["agent_timeout"] != 901 { problems.push("invalid timeout replaced saved value".into()); }
            if !shown().iter().any(|s| s.contains("whole number")) { problems.push("invalid timeout had no explanation".into()); }
        }
        if !row.is_selected() || !all(&view, "setup").is_empty() || shown().iter().any(|s| matches!(s.as_str(), "Save" | "Continue" | "Skip voice" | "Test connection")) {
            problems.push(format!("unexpected page for {expected:?}: {:?}", shown()));
        }
        for width in [theme::CONVERSATION_WIDTH, theme::CONVERSATION_WIDEST + theme::SIDEBAR_WIDTH] {
            view.size_allocate(&gtk::Allocation::new(0, 0, width, theme::PANEL_TALLEST), -1);
            let (offset, span) = saambha::ui::column::span(width);
            let left = (offset + theme::EDGE) as f32;
            let right = (offset + span - theme::EDGE) as f32;
            let page = find(&view, "settings-page").unwrap();
            let controls: Vec<_> = shown_children(&page).into_iter().flat_map(|group| shown_children(&group)).collect();
            if controls.len() < expected.len() { problems.push(format!("missing controls on {expected:?}")); }
            let mut bottom = 0.;
            for item in controls {
                let rect = bounds(&item, &view);
                if rect.y() < bottom + theme::SPACE_M as f32 {
                    problems.push(format!("{} on {expected:?} crowds the previous item", name(&item)));
                }
                bottom = rect.y() + rect.height();
                if (rect.x() - left).abs() > EPSILON || rect.x() + rect.width() > right + EPSILON {
                    problems.push(format!("{} on {expected:?} at {} outside {left}..{right}", name(&item), show(&rect)));
                }
            }
        }
    }
    show_listing(world, false);
    if shown_in(&view, &world.card) { problems.push("closing the sidebar left Settings open".into()); }
    show_listing(world, true);
    if !rows.last().unwrap().is_selected() || !shown().iter().any(|s| s == "Copy version") {
        problems.push("reopening Settings lost the last page".into());
    }
    rail[0].clone().downcast::<gtk::Button>().unwrap().emit_clicked();
    if shown_in(&view, &world.card) {
        problems.push("going back to Conversations still shows the Settings page".to_string());
    }
    show_listing(world, listed);
    report(problems)
}

/// WIN-1: in its window the header is the title bar: what moves the window, at the top, with the
/// window's controls after Back to the card, in place of the card's close, laid out as in the card.
fn in_the_window_the_header_is_its_title_bar(world: &World) -> Result<(), String> {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    world.panel.set_windowed(true);
    let (width, height) = world.laid_out.get();
    world.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
    let mut problems = Vec::new();
    let header = find(&world.card, "header").unwrap();
    if !header.parent().is_some_and(|handle| handle.is::<gtk::WindowHandle>() && world.card.first_child() == Some(handle)) {
        problems.push("the header isn't at the top of the card, moving the window".to_string());
    }
    let tips: Vec<String> = shown_children(&header).iter().filter_map(|item| item.tooltip_text()).map(Into::into).collect();
    let end = ["Back to the card", "Minimize", "Maximize", "Close the window"];
    if !tips.ends_with(&end.map(String::from)) {
        problems.push(format!("the header ends {tips:?}, not {end:?}"));
    }
    for check in [each_headers_items_share_its_centre_line, each_headers_items_are_evenly_spaced] {
        if let Err(why) = check(world) {
            problems.push(why);
        }
    }
    let glyphs: Vec<graphene::Rect> = shown_children(&header).iter().filter(|i| i.has_css_class("icon"))
        .map(|button| bounds(&button.first_child().unwrap(), &world.card)).collect();
    let dot = bounds(&find(&header, "doing").unwrap(), &world.card);
    let title = bounds(&find(&header, "title").unwrap(), &world.card);
    if dot.x() < title.x() + title.width() {
        problems.push(format!("the status dot is at {}, not right of the title, ending at {}", dot.x(), title.x() + title.width()));
    }
    let pop = bounds(&button(&header, "Back to the card").unwrap(), &world.card);
    if dot.x() + dot.width() > pop.x() {
        problems.push(format!("the status dot ends at {}, not left of Back to the card at {}", dot.x() + dot.width(), pop.x()));
    }
    let (edge, card) = (theme::EDGE as f32, bounds(&world.card, &world.card));
    let last = glyphs.last().unwrap();
    for (what, at, on) in [("first", glyphs[0].x(), card.x() + (theme::SPACE_S + theme::ICON_PAD) as f32), ("last", last.x() + last.width(), card.x() + card.width() - edge)] {
        if (at - on).abs() > EPSILON {
            problems.push(format!("the header's {what} icon is at {at}, the window's edge at {on}"));
        }
    }
    world.panel.set_windowed(false);
    show_listing(world, listed);
    if find(&world.card, "header").unwrap().parent().as_ref() != Some(world.card.upcast_ref()) || button(&world.card, "Minimize").is_some_and(|b| b.get_visible()) {
        problems.push("back in the card, the header isn't the card's own, without the window's controls".to_string());
    }
    report(problems)
}

/// Each conversation running has a mark on the right end of its sidebar entry, that stops it.
fn running_conversations_are_marked_on_the_right(world: &World) -> Result<(), String> {
    let marks: Vec<gtk::Widget> = all(&world.card, "running").into_iter().filter(|m| shown_in(m, &world.card)).collect();
    if !matches!(marks.len(), 0 | 2) { // none while the conversations are put away
        return Err(format!("  {} running marks shown, not one for each of the 2 conversations running", marks.len()));
    }
    let mut problems = Vec::new();
    for mark in &marks {
        let entry = mark.parent().unwrap();
        let (at, within) = (bounds(mark, &world.card), bounds(&entry, &world.card));
        if (at.x() + at.width() - within.x() - within.width()).abs() > EPSILON {
            problems.push(format!("  a running mark ends at {}, its entry at {}", at.x() + at.width(), within.x() + within.width()));
        }
        if mark.tooltip_text().as_deref() != Some("Stop") {
            problems.push("  a running mark doesn't say it stops".into());
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

/// Stop shows in the conversation the command runs in, not in another one.
fn stop_shows_only_in_the_commands_conversation(world: &World) -> Result<(), String> {
    let stop = || button(&world.card, "Stop").is_some_and(|b| b.get_visible());
    let running_in = |session: &str| Activity {
        working: vec![Work { conversation: session.into(), task: "Thinking".into(), steps: Vec::new() }],
        ..Activity::default()
    };
    let show = |activity: &Activity| {
        world.panel.show(Some(activity));
        wait_for(|| world.panel.settled(), "what's going on to show");
    };
    show(&running_in("other"));
    let elsewhere = stop();
    show(&running_in("current"));
    let here = stop();
    show(&world.busy);
    match (elsewhere, here) {
        (false, true) => Ok(()),
        _ => Err(format!("  Stop shown in another conversation: {elsewhere}, in the command's: {here}")),
    }
}

/// Active watches show a row with a per-watch hover-to-stop working indicator and leave the main Stop hidden.
fn watched_commands_show_with_per_watch_stop_without_main_stop(world: &World) -> Result<(), String> {
    let watching = Activity {
        watching: vec![Watching { id: 1, conversation: "current".into(), command: "gh pr checks 91 --watch".into() }],
        ..Activity::default()
    };
    world.panel.show(Some(&watching));
    wait_for(|| world.panel.settled(), "watched command to show");

    let mut problems = Vec::new();
    let main_stop = button(&world.card, "Stop").is_some_and(|b| b.get_visible());
    if main_stop {
        problems.push("  main Stop button should stay hidden when only a watch is running".into());
    }
    let watch_stop = button(&world.card, "Stop watching");
    if watch_stop.as_ref().is_none_or(|b| !b.get_visible()) {
        problems.push("  watch row has no visible per-watch Stop button".into());
    }
    walk(&world.card, &world.card, &mut problems);

    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    report(problems)
}

/// CHAT-5: When switching from an idle conversation to one with active tool steps and watches,
/// the target conversation's activity stays hidden until its messages are shown.
fn activity_waits_for_conversation_switch(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let conversations = all(&world.card, "conversations")[0].clone().downcast::<gtk::ListBox>().unwrap();
    let any_steps_visible = || all(&world.card, "steps").iter().any(|w| w.get_visible());
    let stop_visible = || button(&world.card, "Stop").is_some_and(|b| b.get_visible());
    let active_in_current = Activity {
        working: vec![Work {
            conversation: "current".into(),
            task: "Working".into(),
            steps: vec![Step { what: "bash: cargo test".into(), done: false }],
        }],
        watching: vec![Watching { id: 1, conversation: "current".into(), command: "gh pr checks --watch".into() }],
        ..Activity::default()
    };

    conversations.row_at_index(1).unwrap().emit_activate();
    world.panel.show(Some(&active_in_current));
    wait_for(|| world.panel.settled(), "idle conversation to show");
    if any_steps_visible() || stop_visible() {
        problems.push("  idle conversation showed activity belonging to another conversation".into());
    }

    conversations.row_at_index(0).unwrap().emit_activate();
    if any_steps_visible() || stop_visible() {
        problems.push("  target conversation's activity appeared before its messages loaded".into());
    }

    world.panel.show(Some(&active_in_current));
    if any_steps_visible() || stop_visible() {
        problems.push("  status update painted target conversation's activity before its messages loaded".into());
    }

    wait_for(|| world.panel.settled(), "target conversation to show");
    let visible_step_boxes = all(&world.card, "steps").iter().filter(|w| w.get_visible()).count();
    if visible_step_boxes != 2 || !stop_visible() {
        problems.push(format!("  after switch settled: expected 2 visible activity boxes and Stop, got {visible_step_boxes} boxes and stop={}", stop_visible()));
    }

    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    report(problems)
}

/// Send, Stop and Pause (all shown: a reply is being spoken) are the same size.
fn send_stop_and_pause_are_one_size(world: &World) -> Result<(), String> {
    let sizes: Vec<(String, f32, f32)> = all(&world.card, "action").iter().filter(|b| shown_in(b, &world.card))
        .map(|b| { let r = bounds(b, &world.card); (b.tooltip_text().unwrap_or_default().to_string(), r.width(), r.height()) }).collect();
    let one_size = sizes.windows(2).all(|w| (w[0].1 - w[1].1).abs() < EPSILON && (w[0].2 - w[1].2).abs() < EPSILON);
    match (sizes.len(), one_size) {
        (3, true) => Ok(()),
        _ => Err(format!("  the buttons (name, width, height): {sizes:?}")),
    }
}

/// The running command's steps are listed, the last with the working indicator, the others checked, each's text
/// a gap after its mark; a reply's steps are folded into one line, how long the run took on its right end, that opens without anything
/// overlapping or poking out.
fn the_steps_show_as_they_run_then_fold_away(world: &World) -> Result<(), String> {
    scroll_to_the_top(world); // to the exchange with steps, built as it's scrolled up to
    let mut problems = Vec::new();
    let steps = all(&world.card, "steps");
    let folded: Vec<gtk::Expander> = steps.iter().filter_map(|s| s.clone().downcast::<gtk::Expander>().ok()).collect();
    let labels = |expander: &gtk::Expander| expander.label_widget().map(|w| shown_children(&w)).unwrap_or_default()
        .into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).collect::<Vec<_>>();
    match folded.as_slice() {
        [reply] => match labels(reply).as_slice() {
            [count, time] if count.label() == "2 steps" && time.label() == "3.2s" && !reply.is_expanded() => {
                let (whole, price) = (bounds(&reply.label_widget().unwrap(), &world.card), bounds(time, &world.card));
                if (whole.x() + whole.width() - price.x() - price.width()).abs() > 0.5 {
                    problems.push(format!("the run's time isn't on the right end: it ends at {}, the line at {}",
                                          price.x() + price.width(), whole.x() + whole.width()));
                }
                if time.tooltip_text().is_none_or(|tip| !tip.contains("Cache read")) {
                    problems.push("the run's time doesn't say what it took on hover".into());
                }
            }
            shown => problems.push(format!("the reply's steps aren't one closed \"2 steps\" and \"3.2s\": {:?}, open: {}",
                                           shown.iter().map(|l| l.label()).collect::<Vec<_>>(), reply.is_expanded())),
        },
        _ => problems.push(format!("the reply's steps aren't folded into one line: {} folded", folded.len())),
    }
    let running = steps.iter().find(|s| !s.is::<gtk::Expander>()).map(shown_children).unwrap_or_default();
    let marks: Vec<(bool, bool)> = running.iter().map(|row| (find(row, "done").is_some(), find(row, "working").is_some())).collect();
    if marks != [(true, false), (false, true)] {
        problems.push(format!("the running command's steps aren't one checked, then one working (checked, working): {marks:?}"));
    }
    let lines_up = |rows: &[gtk::Widget], problems: &mut Vec<String>| {
        for row in rows {
            let parts = shown_children(row);
            let (mark, text) = (bounds(&parts[0], &world.card), bounds(&parts[1], &world.card));
            if (mark.width() - theme::ICON as f32).abs() > EPSILON || (text.x() - (mark.x() + mark.width() + theme::GAP as f32)).abs() > EPSILON {
                problems.push(format!("{}: its mark is {} wide and its text {} after it, not {} and {}",
                                      name(&parts[1]), mark.width(), text.x() - mark.x() - mark.width(), theme::ICON, theme::GAP));
            }
        }
    };
    lines_up(&running, &mut problems);
    if let [reply] = folded.as_slice() {
        reply.set_expanded(true);
        show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
        walk(&world.card, &world.card, &mut problems);
        lines_up(&reply.child().map(|list| shown_children(&list)).unwrap_or_default(), &mut problems);
        reply.set_expanded(false);
        show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
    }
    report(problems)
}

/// CHAT-5: When a command is working in the shown conversation with no active tool step (before the
/// first tool call, during compaction, or after every step finishes), a working-indicator row shows the task
/// label; when idle or running in another conversation, no live activity shows.
fn thinking_indicator_shows_while_working_without_active_step(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let live_rows = || -> Vec<(bool, bool, String)> {
        all(&world.card, "steps").into_iter()
            .filter(|s| !s.is::<gtk::Expander>() && s.get_visible())
            .flat_map(|s| shown_children(&s))
            .map(|row| {
                let checked = find(&row, "done").is_some();
                let working = find(&row, "working").is_some();
                let label = first_of::<gtk::Label>(&row).map(|l| l.label().to_string()).unwrap_or_default();
                (checked, working, label)
            })
            .collect()
    };
    let show = |activity: &Activity| {
        world.panel.show(Some(activity));
        wait_for(|| world.panel.settled(), "activity to show");
        show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
    };

    show(&Activity {
        working: vec![Work { conversation: "current".into(), task: "Thinking".into(), steps: Vec::new() }],
        ..Activity::default()
    });
    let thinking = live_rows();
    if thinking != [(false, true, "Thinking".into())] {
        problems.push(format!("  before any step: expected [(false, true, \"Thinking\")], got {thinking:?}"));
    }
    walk(&world.card, &world.card, &mut problems);

    show(&Activity {
        working: vec![Work { conversation: "current".into(), task: "Compacting".into(), steps: Vec::new() }],
        ..Activity::default()
    });
    let compacting = live_rows();
    if compacting != [(false, true, "Compacting".into())] {
        problems.push(format!("  during compaction: expected [(false, true, \"Compacting\")], got {compacting:?}"));
    }

    show(&Activity {
        working: vec![Work {
            conversation: "current".into(),
            task: "Thinking".into(),
            steps: vec![Step { what: "skill spotify".into(), done: true }],
        }],
        ..Activity::default()
    });
    let after_steps = live_rows();
    if after_steps != [(true, false, "skill spotify".into()), (false, true, "Thinking".into())] {
        problems.push(format!("  after all steps done: expected checked step + Thinking working indicator, got {after_steps:?}"));
    }

    show(&Activity {
        working: vec![Work { conversation: "other".into(), task: "Thinking".into(), steps: Vec::new() }],
        ..Activity::default()
    });
    let elsewhere = live_rows();
    if !elsewhere.is_empty() {
        problems.push(format!("  running in another conversation: expected no live rows, got {elsewhere:?}"));
    }

    show(&Activity::default());
    let idle = live_rows();
    if !idle.is_empty() {
        problems.push(format!("  when idle: expected no live rows, got {idle:?}"));
    }

    show(&world.busy);
    report(problems)
}

/// A long conversation opens with only its latest exchanges; scrolled up to the top, the ones before
/// come in, above what's in view, which stays where it was, till all are there.
fn a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up(world: &World) -> Result<(), String> {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let settle = || {
        show_listing(world, listed);
        while glib::MainContext::default().iteration(false) {}
        show_listing(world, listed);
    };
    let conversations = all(&world.card, "conversations")[0].clone().downcast::<gtk::ListBox>().unwrap();
    let open = |row: i32| {
        conversations.row_at_index(row).unwrap().emit_activate();
        wait_for(|| world.panel.settled(), "the conversation opened to show");
        settle();
    };
    let last = (0..).take_while(|row| conversations.row_at_index(*row).is_some()).count() as i32 - 1;
    let said = || all(&world.card, "said").into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).map(|l| l.label().to_string()).collect::<Vec<_>>();
    let scroller = find(&main_widget(world), "chat").unwrap().ancestor(gtk::ScrolledWindow::static_type()).unwrap().downcast::<gtk::ScrolledWindow>().unwrap();
    open(last); // the long conversation, the oldest
    let mut problems = Vec::new();
    let first = said();
    if first.len() >= LONG as usize || first.last().cloned() != Some(format!("long {}", LONG - 1)) {
        problems.push(format!("  opened, it shows {} of its {LONG} exchanges, the last {:?}", first.len(), first.last()));
    }
    let held = |problems: &mut Vec<String>| if said().len() > 90 {
        problems.push(format!("  it holds {} exchanges, more than the 3 pages of 30 it keeps", said().len()));
    };
    let adjustment = scroller.vadjustment();
    // scrolled up, what comes in above is put before what was seen, till it starts with the first
    let mut seen = first.clone();
    while seen[0] != "long 0" {
        // where the top exchange is in view, scrolled to the top: where it is in the chat
        let top = all(&world.card, "said")[0].clone();
        let in_chat = || bounds(&top, &find(&main_widget(world), "chat").unwrap()).y();
        let was = in_chat();
        adjustment.set_value(adjustment.lower() + 1.0); // off the top, so going to it reaches it again
        adjustment.set_value(adjustment.lower());
        wait_for(|| said().first() != seen.first(), "the exchanges before to come in");
        settle();
        let now = said();
        let Some(at) = now.iter().position(|said| *said == seen[0]) else {
            problems.push("  what was in view was let go".into());
            break;
        };
        let is = in_chat() - adjustment.value() as f32;
        if (is - was).abs() > 1.0 {
            problems.push(format!("  what was in view moved from {was} to {is} as the exchanges before it came in"));
        }
        seen.splice(0..0, now[..at].iter().cloned());
        held(&mut problems);
    }
    if seen != (0..LONG).map(|i| format!("long {i}")).collect::<Vec<_>>() {
        problems.push(format!("  scrolled to the top, it showed {} of its {LONG} exchanges, not all in order", seen.len()));
    }
    // scrolled back down, those let go come back, after what's in view, till the latest
    let mut last = said().last().cloned().unwrap_or_default();
    while last != format!("long {}", LONG - 1) {
        adjustment.set_value(adjustment.upper() - adjustment.page_size() - 1.0); // off the end, so going to it reaches it again
        adjustment.set_value(adjustment.upper() - adjustment.page_size());
        wait_for(|| said().last() != Some(&last), "the exchanges after to come in");
        settle();
        let now = said();
        let Some(at) = now.iter().position(|said| *said == last) else {
            problems.push("  scrolled down, what was in view was let go".into());
            break;
        };
        if at + 1 == now.len() {
            problems.push(format!("  scrolled down to {last}, the exchanges after it didn't come back"));
            break;
        }
        let expected: Vec<String> = (0..LONG).map(|i| format!("long {i}")).skip_while(|said| *said != now[0]).take(now.len()).collect();
        if now != expected {
            problems.push(format!("  scrolled down, it shows {now:?}, not in order"));
            break;
        }
        held(&mut problems);
        last = now.last().cloned().unwrap_or_default();
    }
    open(0);
    report(problems)
}

/// Clearing a tall list of live steps and settling into the reply leaves the chat scrolled to the
/// bottom, without aborting when the chat shrinks first; scrolling up afterwards stays where left.
fn a_new_reply_after_many_steps_scrolls_to_the_end(world: &World) -> Result<(), String> {
    let scroller = find(&main_widget(world), "chat").unwrap().ancestor(gtk::ScrolledWindow::static_type()).unwrap().downcast::<gtk::ScrolledWindow>().unwrap();
    let adjustment = scroller.vadjustment();
    let end = |a: &gtk::Adjustment| (a.upper() - a.page_size()).max(0.0);
    let wait_frames = |n: u32| {
        let frames = Rc::new(Cell::new(0u32));
        let count = frames.clone();
        scroller.add_tick_callback(move |_, _| {
            count.set(count.get() + 1);
            if count.get() >= n { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
        wait_for(|| frames.get() >= n, "scroll frames to tick");
    };
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map");
    let many_steps = Activity {
        working: vec![Work {
            conversation: "current".into(),
            task: "Working".into(),
            steps: (0..60).map(|i| Step { what: format!("bash: step {i}"), done: i < 59 }).collect(),
        }],
        ..Activity::default()
    };
    world.panel.show(Some(&many_steps));
    wait_for(|| world.panel.settled(), "many steps to show");
    wait_frames(6);
    let tall_upper = adjustment.upper();
    let mut problems = Vec::new();
    if (adjustment.value() - end(&adjustment)).abs() > 1.0 {
        problems.push(format!("  with 60 steps, value {} != end {}", adjustment.value(), end(&adjustment)));
    }
    // Clear the steps (shrinking upper sharply), then let layout and scroll_to_end settle.
    world.panel.show(Some(&Activity::default()));
    wait_for(|| world.panel.settled(), "idle state to show");
    wait_frames(6);
    if adjustment.upper() >= tall_upper - 100.0 {
        problems.push(format!("  clearing 60 steps didn't shrink upper: was {tall_upper}, now {}", adjustment.upper()));
    }
    if (adjustment.value() - end(&adjustment)).abs() > 1.0 {
        problems.push(format!("  after clearing steps, value {} != end {}", adjustment.value(), end(&adjustment)));
    }
    // Scrolling up (short of the top edge, which loads older rows) is respected once settled.
    let mid = (end(&adjustment) / 2.0).max(10.0);
    adjustment.set_value(mid);
    wait_frames(4);
    if (adjustment.value() - mid).abs() > 1.0 {
        problems.push(format!("  scrolling up to {mid} moved to {}", adjustment.value()));
    }
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    world.panel.focus();
    world._window.set_visible(false);
    report(problems)
}

/// Sending a message or receiving a reply in the shown conversation appends rows in place without
/// rebuilding existing widgets, keeps the end in view while at the bottom, and respects scrolling up.
fn new_messages_append_in_place_and_scroll_to_the_end(world: &World) -> Result<(), String> {
    let scroller = find(&main_widget(world), "chat").unwrap().ancestor(gtk::ScrolledWindow::static_type()).unwrap().downcast::<gtk::ScrolledWindow>().unwrap();
    let adjustment = scroller.vadjustment();
    let end = |a: &gtk::Adjustment| (a.upper() - a.page_size()).max(0.0);
    let wait_frames = |n: u32| {
        let frames = Rc::new(Cell::new(0u32));
        let count = frames.clone();
        scroller.add_tick_callback(move |_, _| {
            count.set(count.get() + 1);
            if count.get() >= n { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
        wait_for(|| frames.get() >= n, "scroll frames to tick");
    };
    // Kept in the history as Saambha keeps them, behind the panel's back.
    let history = rusqlite::Connection::open(world._dir.path().join("history.sqlite3")).unwrap();
    let (current, last_at): (i64, f64) = history.query_row("SELECT id, last_at FROM conversations WHERE session = 'current'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    let ask = |time: f64, said: &str| -> i64 {
        history.execute("UPDATE conversations SET last_at = ?1 WHERE id = ?2", (time, current)).unwrap();
        history.query_row("INSERT INTO exchanges(conversation_id, asked_at, said) VALUES (?1, ?2, ?3) RETURNING id", (current, time, said), |row| row.get(0)).unwrap()
    };
    let answer = |exchange: i64, reply: &str| history.execute("UPDATE exchanges SET reply = ?1 WHERE id = ?2", (reply, exchange)).unwrap();
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map");
    world.panel.focus();
    wait_frames(4);

    let first_before = all(&world.card, "said")[0].clone();
    let mut problems = Vec::new();

    // 1. New user message arrives (pending reply): appended in place, scrolled to the end.
    world.panel.show(Some(&Activity::default()));
    wait_for(|| world.panel.settled(), "idle before send");
    wait_frames(4);
    let sent = ask(1_796_100_240.0, "what u waiting for");
    world.panel.show(None);
    wait_for(|| world.panel.settled(), "sent message to show");
    wait_frames(4);
    if first_before.parent().is_none() {
        problems.push("  existing bubble was rebuilt instead of appending the sent message in place".into());
    }
    if (adjustment.value() - end(&adjustment)).abs() > 1.0 {
        problems.push(format!("  after sending message, value {} != end {}", adjustment.value(), end(&adjustment)));
    }
    if let Some(last_said) = all(&world.card, "said").into_iter().last()
        && let Some(bounds) = last_said.compute_bounds(&scroller)
        && f64::from(bounds.y() + bounds.height()) > f64::from(scroller.height()) + 1.0
    {
        problems.push(format!("  after sending message, new bubble is below viewport ({}..{} > {})", bounds.y(), bounds.y() + bounds.height(), scroller.height()));
    }

    // 2. Reply arrives for that message: still appended in place, still scrolled to the end.
    answer(sent, "All checks passed.");
    world.panel.show(None);
    wait_for(|| world.panel.settled(), "reply to show");
    wait_frames(4);
    if first_before.parent().is_none() {
        problems.push("  existing bubble was rebuilt instead of appending the reply in place".into());
    }
    if (adjustment.value() - end(&adjustment)).abs() > 1.0 {
        problems.push(format!("  after reply arrived, value {} != end {}", adjustment.value(), end(&adjustment)));
    }
    if let Some(last_reply) = all(&world.card, "reply").into_iter().last()
        && let Some(bounds) = last_reply.compute_bounds(&scroller)
        && f64::from(bounds.y() + bounds.height()) > f64::from(scroller.height()) + 1.0
    {
        problems.push(format!("  after reply arrived, new bubble is below viewport ({}..{} > {})", bounds.y(), bounds.y() + bounds.height(), scroller.height()));
    }

    // 3. User scrolls up; another message arrives and does not yank them away from what they're reading.
    let mid = (end(&adjustment) / 2.0).max(10.0);
    adjustment.set_value(mid);
    wait_frames(2);
    answer(ask(1_796_100_300.0, "follow up"), "Noted.");
    world.panel.show(None);
    wait_for(|| world.panel.settled(), "follow up to show");
    wait_frames(4);
    if (adjustment.value() - mid).abs() > 1.0 {
        problems.push(format!("  scrolled up to {mid}, new message yanked scroll to {}", adjustment.value()));
    }

    history.execute("DELETE FROM exchanges WHERE id >= ?1", [sent]).unwrap();
    history.execute("UPDATE conversations SET last_at = ?1 WHERE id = ?2", (last_at, current)).unwrap();
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "history restored");
    world.panel.focus();
    world._window.set_visible(false);
    report(problems)
}

/// Every message, and the text in a reply's components, can be selected and take the keyboard, so
/// Ctrl+C copies from it, without being selected whole when it does.
fn messages_can_be_copied(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let labels: Vec<gtk::Label> = ["said", "reply", "ui-text", "ui-cell", "ui-value"].iter()
        .flat_map(|class| all(&world.card, class)).filter_map(|w| w.downcast::<gtk::Label>().ok()).collect();
    if labels.is_empty() {
        problems.push("no messages to copy from".into());
    }
    for label in &labels {
        if !label.is_selectable() || !label.is_focusable() {
            problems.push(format!("{}: selectable {}, takes the keyboard {}", name(label.upcast_ref()), label.is_selectable(), label.is_focusable()));
        }
    }
    if let Some(label) = labels.first() {
        label.grab_focus();
        if label.selection_bounds().is_some() {
            problems.push(format!("{}: selected whole on taking the keyboard", name(label.upcast_ref())));
        }
    }
    world.panel.focus();
    report(problems)
}

/// Drags the context bar's mark the way GTK would, from where it is by [dx], and lets it go.
fn drag_mark(bar: &gtk::DrawingArea, from: f64, dx: f64) {
    let drag = bar.observe_controllers().into_iter().filter_map(|c| c.ok().and_downcast::<gtk::GestureDrag>()).next().expect("the mark's drag");
    drag.emit_by_name::<()>("drag-begin", &[&from, &0.0]);
    drag.emit_by_name::<()>("drag-update", &[&dx, &0.0]);
    drag.emit_by_name::<()>("drag-end", &[&dx, &0.0]);
}

fn the_auto_compact_mark_is_dragged_along_the_context_bar(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let context = find(&world.card, "context").ok_or("no context bar")?;
    let bar = context.first_child().and_downcast::<gtk::DrawingArea>().ok_or("the context bar draws nothing")?;
    let width = f64::from(bar.width());
    let kept = || std::fs::read_to_string(world._dir.path().join("preferences.json")).ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()).and_then(|kept| kept["auto_compact"].as_f64());
    let tip = || context.tooltip_text().unwrap_or_default().to_string();

    drag_mark(&bar, width * 0.75, -width * 0.35);
    if !tip().contains("Compacted past 40%") {
        problems.push(format!("dragged to 40%, the tip says {:?}", tip()));
    }
    if kept().is_none_or(|kept| (kept - 0.40).abs() > 0.01) {
        problems.push(format!("dragged to 40%, kept {:?}", kept()));
    }
    drag_mark(&bar, width * 0.40, -width);
    if kept() != Some(0.10) {
        problems.push(format!("dragged past the left end, kept {:?} not 10%", kept()));
    }
    drag_mark(&bar, width * 0.10, width * 0.65);
    if kept().is_none_or(|kept| (kept - 0.75).abs() > 0.01) || !tip().contains("Compacted past 75%") {
        problems.push(format!("dragged back to 75%, kept {:?}, the tip says {:?}", kept(), tip()));
    }
    drag_mark(&bar, width * 0.2, width * 0.5);
    if kept().is_none_or(|kept| (kept - 0.75).abs() > 0.01) {
        problems.push(format!("dragging off the mark moved it to {:?}", kept()));
    }
    report(problems)
}

/// Every problem under [widget]: children overlapping in a row or column, poking out of what holds
/// them (but what scrolls, which is bigger than its window on purpose), and text cut off.
fn walk(widget: &gtk::Widget, card: &gtk::Widget, problems: &mut Vec<String>) {
    if widget.is::<gtk::Scrollbar>() {
        return; // GTK lays out its own parts, the slider a pixel past its trough
    }
    let children = shown_children(widget);
    let outer = bounds(widget, card);
    let scrolls = widget.is::<gtk::ScrolledWindow>() || widget.is::<gtk::Viewport>();
    for child in &children {
        let inner = bounds(child, card);
        if !scrolls && !within(&inner, &outer) {
            problems.push(format!("{} ({}) pokes out of {} ({})", name(child), show(&inner), name(widget), show(&outer)));
        }
        if let Some(label) = child.downcast_ref::<gtk::Label>() {
            let natural = label.layout().pixel_size().0;
            let cut = (label.width() as f32) + EPSILON < natural as f32 && label.ellipsize() == gtk::pango::EllipsizeMode::None && !label.wraps();
            if cut {
                problems.push(format!("{} is cut off: {} wide, its text {natural}", name(child), label.width()));
            }
        }
    }
    if widget.is::<gtk::Box>() || widget.is::<gtk::ListBox>() {
        for (i, a) in children.iter().enumerate() {
            for b in &children[i + 1..] {
                if overlap(&bounds(a, card), &bounds(b, card)) {
                    problems.push(format!("{} and {} overlap in {}", name(a), name(b), name(widget)));
                }
            }
        }
    }
    for child in &children {
        walk(child, card, problems);
    }
}

/// [widget]'s children that are shown and take up room.
fn shown_children(widget: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut shown = Vec::new();
    let mut child = widget.first_child();
    while let Some(this) = child {
        if this.get_visible() && this.is_child_visible() && this.width() > 0 && this.height() > 0 {
            shown.push(this.clone());
        }
        child = this.next_sibling();
    }
    shown
}

/// Whether [widget] and everything between it and [root] is set to show.
fn shown_in(widget: &gtk::Widget, root: &gtk::Widget) -> bool {
    let mut at = Some(widget.clone());
    while let Some(this) = at {
        if !this.get_visible() || !this.is_child_visible() {
            return false;
        }
        if &this == root {
            return true;
        }
        at = this.parent();
    }
    true
}

/// The widgets under [widget] (it too) with the CSS class [class], shown or not, in order.
fn all(widget: &gtk::Widget, class: &str) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    if widget.has_css_class(class) {
        found.push(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(this) = child {
        found.extend(all(&this, class));
        child = this.next_sibling();
    }
    found
}

fn find(widget: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    all(widget, class).into_iter().next()
}

/// The button under [widget] with the tooltip [tooltip].
fn button(widget: &gtk::Widget, tooltip: &str) -> Option<gtk::Widget> {
    all(widget, "icon").into_iter().find(|b| b.tooltip_text().as_deref() == Some(tooltip))
}

fn first_of<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
    if let Some(found) = widget.downcast_ref::<T>() {
        return Some(found.clone());
    }
    let mut child = widget.first_child();
    while let Some(this) = child {
        if let Some(found) = first_of::<T>(&this) {
            return Some(found);
        }
        child = this.next_sibling();
    }
    None
}

/// The conversation's side of the panel: the card's last part.
fn main_widget(world: &World) -> gtk::Widget {
    world.card.last_child().and_then(|body| body.last_child()).unwrap()
}

/// The card within its border: where the header and the row below it are laid out.
fn inside_the_border(world: &World) -> graphene::Rect {
    let card = bounds(&world.card, &world.card);
    let h = theme::HAIRLINE as f32;
    graphene::Rect::new(card.x() + h, card.y() + h, card.width() - 2.0 * h, card.height() - 2.0 * h)
}

fn main_side(world: &World) -> graphene::Rect {
    bounds(&main_widget(world), &world.card)
}

/// What [widget] shows: an icon button's glyph (as wide as its ink), anything else's own box.
fn drawn(widget: &gtk::Widget, card: &gtk::Widget) -> graphene::Rect {
    match widget.first_child().filter(|_| widget.has_css_class("icon")) {
        Some(glyph) => bounds(&glyph, card),
        None => bounds(widget, card),
    }
}

fn bounds(widget: &impl IsA<gtk::Widget>, card: &gtk::Widget) -> graphene::Rect {
    widget.compute_bounds(card).unwrap_or_else(|| panic!("{} has no bounds", name(widget.upcast_ref())))
}

fn within(inner: &graphene::Rect, outer: &graphene::Rect) -> bool {
    inner.x() + EPSILON >= outer.x() && inner.y() + EPSILON >= outer.y()
        && inner.x() + inner.width() <= outer.x() + outer.width() + EPSILON
        && inner.y() + inner.height() <= outer.y() + outer.height() + EPSILON
}

fn overlap(a: &graphene::Rect, b: &graphene::Rect) -> bool {
    a.x() + EPSILON < b.x() + b.width() && b.x() + EPSILON < a.x() + a.width()
        && a.y() + EPSILON < b.y() + b.height() && b.y() + EPSILON < a.y() + a.height()
}

/// A widget, as a person would know it: its kind, its classes, and its words.
fn name(widget: &gtk::Widget) -> String {
    let words = widget.downcast_ref::<gtk::Label>().map(|l| format!(" {:?}", l.label().chars().take(30).collect::<String>()))
        .or_else(|| widget.downcast_ref::<gtk::Button>().and_then(|b| b.tooltip_text()).map(|t| format!(" {t:?}")))
        .unwrap_or_default();
    format!("{}{}{words}", widget.type_().name(), widget.css_classes().iter().map(|c| format!(".{c}")).collect::<String>())
}

fn show(rect: &graphene::Rect) -> String {
    format!("{},{} {}x{}", rect.x(), rect.y(), rect.width(), rect.height())
}

fn report(problems: Vec<String>) -> Result<(), String> {
    if problems.is_empty() { Ok(()) } else { Err(problems.iter().map(|p| format!("  {p}")).collect::<Vec<_>>().join("\n")) }
}

fn settle(w: &World) {
    wait_for(|| w.panel.settled(), "the panel to settle");
    while glib::MainContext::default().iteration(false) {}
}

/// CHAT-7: Generic floating toast overlay shows above the footer, replaces an active toast after
/// running its dismiss callback, and hides on dismiss.
fn toast_overlay_shows_replaces_and_dismisses(w: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let first_dismissed = Rc::new(Cell::new(false));
    let second_dismissed = Rc::new(Cell::new(false));
    let flag1 = first_dismissed.clone();
    w.panel.show_toast("First toast", Some(ToastAction { label: "Undo".into(), run: Box::new(|| {}) }), Some(Box::new(move || flag1.set(true))));
    let (width, height) = w.laid_out.get();
    w.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
    if !w.panel.toast_visible() {
        problems.push("toast didn't become visible".into());
    }
    if let (Some(toast), Some(footer)) = (find(&w.card, "toast"), find(&w.card, "footer")) {
        let toast_box = bounds(&toast, &w.card);
        let footer_box = bounds(&footer, &w.card);
        let main = main_side(w);
        if !within(&toast_box, &main) {
            problems.push(format!("toast ({}) pokes out of conversation pane ({})", show(&toast_box), show(&main)));
        }
        if toast_box.y() + toast_box.height() > footer_box.y() + EPSILON {
            problems.push(format!("toast ({}) overlaps footer ({})", show(&toast_box), show(&footer_box)));
        }
    } else {
        problems.push("toast or footer widget not found".into());
    }
    let flag2 = second_dismissed.clone();
    w.panel.show_toast("Second toast", None, Some(Box::new(move || flag2.set(true))));
    settle(w);
    if !first_dismissed.get() {
        problems.push("replacing toast didn't run the first toast's dismiss callback".into());
    }
    if second_dismissed.get() || !w.panel.toast_visible() {
        problems.push("second toast should still be visible".into());
    }
    w.panel.dismiss_toast();
    settle(w);
    if !second_dismissed.get() || w.panel.toast_visible() {
        problems.push("dismiss_toast didn't hide toast or run dismiss callback".into());
    }
    report(problems)
}

/// CHAT-8: Pinning puts a conversation under "Pinned" with a pin icon and unpinned under "Recent";
/// unpinning removes the headings and restores the flat list.
fn pin_and_unpin_conversations(w: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    w.panel.toggle_pin("earlier");
    settle(w);
    let headings: Vec<String> = all(&w.card, "section-label")
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Label>().ok().map(|l| l.label().to_string()))
        .collect();
    if headings != ["Pinned", "Recent"] {
        problems.push(format!("expected [Pinned, Recent] headings when pinned, got {headings:?}"));
    }
    if all(&w.card, "pin-mark").len() != 1 {
        problems.push(format!("expected 1 pin icon, got {}", all(&w.card, "pin-mark").len()));
    }
    // Clean up by unpinning.
    w.panel.toggle_pin("earlier");
    settle(w);
    if !all(&w.card, "section-label").is_empty() {
        problems.push("section headings should disappear when nothing is pinned".into());
    }
    report(problems)
}

/// CHAT-6, CHAT-8, CHAT-9: no menu in the header; a row's menu sits right of its subtask toggle, as tall and
/// on its centre line; the open conversation's row menu Pins, Unpins and
/// Deletes it, with Undo, and the delete is kept once Saambha exits with its toast still up.
fn a_rows_menu_pins_and_deletes_its_conversation(_: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let w = world(); // its own, as it deletes the conversation open
    settle(&w);
    if button(&find(&w.card, "header").unwrap(), "Menu").is_some() {
        problems.push("  the header has a menu".into());
    }
    let list = || all(&w.card, "conversations")[0].clone().downcast::<gtk::ListBox>().unwrap();
    for row in (0..).map_while(|n| list().row_at_index(n)) {
        let menus = all(row.upcast_ref(), "row-menu");
        let tips: Vec<Option<String>> = menus.iter().map(|b| b.tooltip_text().map(Into::into)).collect();
        let nested = row.child().is_some_and(|c| c.has_css_class("nested"));
        let expected: Vec<Option<String>> = if nested || row.has_css_class("section-heading") { vec![] } else { vec![Some("Conversation menu".into())] };
        if tips != expected {
            problems.push(format!("  row {} has menus with tooltips {tips:?}, not {expected:?}", row.index()));
        }
        if let (Some(menu), Some(toggle)) = (menus.first(), find(row.upcast_ref(), "accordion-toggle")) {
            let shown = (menu.is_visible(), toggle.is_visible());
            // Measured at the row's width rather than laid out again, so the card is laid out once.
            let height_with = |revealed: bool| {
                menu.set_visible(revealed);
                toggle.set_visible(revealed);
                row.measure(gtk::Orientation::Vertical, row.width()).1
            };
            let (hidden, revealed) = (height_with(false), height_with(true));
            if hidden != revealed {
                problems.push(format!("  row {} is {hidden}px tall with its menu and toggle hidden, {revealed}px shown", row.index()));
            }
            let (width, height) = w.laid_out.get();
            w.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
            let (m, t) = (bounds(menu, &w.card), bounds(&toggle, &w.card));
            if m.height() != t.height() || m.y() + m.height() / 2. != t.y() + t.height() / 2. {
                problems.push(format!("  row {}'s menu {} isn't the height and centre line of its subtask toggle {}", row.index(), show(&m), show(&t)));
            }
            if m.x() < t.x() + t.width() {
                problems.push(format!("  row {}'s menu {} isn't right of its subtask toggle {}", row.index(), show(&m), show(&t)));
            }
            menu.set_visible(shown.0);
            toggle.set_visible(shown.1);
        }
    }
    let click = |tooltip: &str| {
        let Some(row) = list().selected_row() else { return false };
        let Some(item) = all(row.upcast_ref(), "item").into_iter().find(|b| b.tooltip_text().as_deref() == Some(tooltip)) else { return false };
        item.downcast::<gtk::Button>().unwrap().emit_clicked();
        settle(&w);
        true
    };
    let headings = || all(&w.card, "section-label").into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Label>().ok().map(|l| l.label().to_string())).collect::<Vec<_>>();
    let rows = || {
        let list = list();
        (0..).take_while(|n| list.row_at_index(*n).is_some()).count()
    };
    let pinned = || std::fs::read_to_string(w._dir.path().join("pinned.json")).unwrap_or_default().contains("current");

    if !click("Pin this conversation to the top") {
        return Err("  no Pin in the row's menu".into());
    }
    if headings() != ["Pinned", "Recent"] || !pinned() {
        problems.push(format!("  pinned from the menu: headings {:?}, kept {}", headings(), pinned()));
    }
    click("Unpin this conversation");
    if !headings().is_empty() || pinned() {
        problems.push(format!("  unpinned from the menu: headings {:?}, kept {}", headings(), pinned()));
    }

    let before = rows();
    if !click("Delete this conversation") {
        return Err("  no Delete in the row's menu".into());
    }
    if rows() != before - 1 || !w.panel.toast_visible() {
        problems.push(format!("  deleted from the menu: {} rows of {before}, toast {}", rows(), w.panel.toast_visible()));
    }
    if let Some(undo) = find(&w.card, "toast-action").and_then(|b| b.downcast::<gtk::Button>().ok()) {
        undo.emit_clicked();
        settle(&w);
    }
    if rows() != before {
        problems.push(format!("  undone: {} rows of {before}", rows()));
    }

    click("Delete this conversation");
    w.panel.quitting(); // as Saambha does when it exits
    settle(&w);
    let history = rusqlite::Connection::open(w._dir.path().join("history.sqlite3")).unwrap();
    let kept: i64 = history.query_row("SELECT count(*) FROM conversations WHERE session = 'current'", [], |row| row.get(0)).unwrap();
    if kept != 0 {
        problems.push("  exiting with the toast up didn't erase the conversation".into());
    }
    report(problems)
}

/// CHAT-9: Deleting removes a conversation immediately and offers Undo; Undo restores it, while
/// dismissing the toast permanently erases it from history.
fn delete_conversation_with_undo_and_commit(w: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let count_rows = |card: &gtk::Widget| -> usize {
        let Some(list) = all(card, "conversations").into_iter().next().and_then(|widget| widget.downcast::<gtk::ListBox>().ok()) else { return 0 };
        let mut n = 0;
        while list.row_at_index(n).is_some() {
            n += 1;
        }
        n as usize
    };
    let before = count_rows(&w.card);
    w.panel.delete_conversation("earlier".into(), "merge vs rebase".into());
    settle(w);
    if count_rows(&w.card) != before - 1 {
        problems.push(format!("expected {} rows after delete, got {}", before - 1, count_rows(&w.card)));
    }
    if !w.panel.toast_visible() {
        problems.push("Undo toast didn't appear after delete".into());
    }
    // Click Undo on the toast and verify restoration.
    let Some(undo) = find(&w.card, "toast-action").and_then(|widget| widget.downcast::<gtk::Button>().ok()) else {
        return Err("  Undo button not found on toast".into());
    };
    undo.emit_clicked();
    settle(w);
    if w.panel.toast_visible() {
        problems.push("toast stayed visible after clicking Undo".into());
    }
    if count_rows(&w.card) != before {
        problems.push(format!("expected {before} rows after Undo, got {}", count_rows(&w.card)));
    }
    // Verify permanent deletion on dismiss in an isolated world so the shared world keeps its fixtures.
    let isolated = world();
    let iso_before = count_rows(&isolated.card);
    isolated.panel.delete_conversation("earlier".into(), "merge vs rebase".into());
    settle(&isolated);
    isolated.panel.dismiss_toast();
    settle(&isolated);
    isolated.panel.show(None);
    settle(&isolated);
    if count_rows(&isolated.card) != iso_before - 1 {
        problems.push(format!("expected {} rows after committed delete, got {}", iso_before - 1, count_rows(&isolated.card)));
    }
    report(problems)
}

/// TASK-3, TASK-4: Opening a task shows its details card and chronological run links with clean
/// geometry and hidden composer; clicking a run opens its full conversation with a back link.
fn task_view_shows_linked_runs_and_opens_a_run_conversation(shared: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let listed = find(&shared.card, "sidebar").unwrap().get_visible();
    let w = world();
    let mut activity = w.busy.clone();
    activity.running.push("task-run-2".into());
    w.panel.show(Some(&activity));
    show_listing(&w, true);
    settle(&w);

    // TASK-4: task run conversations must not appear in the main Conversations list.
    let conv_list = all(&w.card, "conversations").into_iter().next().unwrap();
    let conv_labels: Vec<String> = labels_in(&conv_list);
    if conv_labels.iter().any(|l| l.contains("check openings")) {
        problems.push(format!("task runs leaked into Conversations list: {conv_labels:?}"));
    }

    // Open the Tasks section in the rail and activate the task row.
    let rail = find(&w.card, "rail").unwrap();
    let tasks_button = shown_children(&rail).into_iter().nth(1).unwrap().downcast::<gtk::Button>().unwrap();
    tasks_button.emit_clicked();
    show_listing(&w, true);
    settle(&w);
    let tasks_list = all(&w.card, "conversations").into_iter().nth(1).unwrap().downcast::<gtk::ListBox>().unwrap();
    let row = tasks_list.row_at_index(0).expect("task row");
    row.emit_activate();
    settle(&w);
    show_listing(&w, listed);

    if find(&w.card, "task-about").is_none() {
        problems.push("task view missing details card (.task-about)".into());
    }
    if find(&w.card, "footer").is_some_and(|f| f.get_visible()) {
        problems.push("footer should be hidden in the task view".into());
    }
    let runs = all(&w.card, "task-run");
    if runs.len() != 2 {
        problems.push(format!("expected 2 run links, got {}", runs.len()));
    } else {
        let first = labels_in(&runs[0]);
        let second = labels_in(&runs[1]);
        if !first.iter().any(|l| l == "Finished") || !first.iter().any(|l| l.contains("Two new roles")) {
            problems.push(format!("first run link missing Finished/preview: {first:?}"));
        }
        if !second.iter().any(|l| l == "Running") {
            problems.push(format!("second run link missing Running state: {second:?}"));
        }
    }
    walk(&w.card, &w.card, &mut problems);

    // Clicking the first run opens its conversation with reply, back button, and composer.
    if let Some(first_run) = runs.into_iter().next().and_then(|widget| widget.downcast::<gtk::Button>().ok()) {
        first_run.emit_clicked();
        settle(&w);
        show_listing(&w, listed);
        if find(&w.card, "task-back").is_none() {
            problems.push("task run conversation missing back button (.task-back)".into());
        }
        if !find(&w.card, "footer").is_some_and(|f| f.get_visible()) {
            problems.push("footer should be visible in a task run conversation".into());
        }
        let replies: Vec<String> = all(&w.card, "reply").iter().flat_map(labels_in).collect();
        if !replies.iter().any(|l| l.contains("Two new roles")) {
            problems.push(format!("task run conversation missing its reply: {replies:?}"));
        }
        walk(&w.card, &w.card, &mut problems);

        // Clicking back returns to the task view.
        if let Some(back) = find(&w.card, "task-back").and_then(|widget| widget.downcast::<gtk::Button>().ok()) {
            back.emit_clicked();
            settle(&w);
            if find(&w.card, "task-about").is_none() || all(&w.card, "task-run").len() != 2 {
                problems.push("clicking back did not return to the task view".into());
            }
        }
    }
    report(problems)
}

fn labels_in(widget: &gtk::Widget) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        out.push(label.label().to_string());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        out.extend(labels_in(&c));
        child = c.next_sibling();
    }
    out
}

/// Writes [exchanges] (each as JSON: time, said, reply, details, session, automatic, steps, usage) into
/// a new history database at [path], as any program in its schema could.
fn seed_history(path: &Path, exchanges: &[String]) {
    drop(saambha::history::open(path, &saambha::history::Tuning { busy: std::time::Duration::from_secs(5), cache_kib: 64 }, || 0.0).unwrap());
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
