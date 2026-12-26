use super::*;

use json_blocks::Component;
use saambha::agent::reply;

/// CHAT-33, COMP-5: a flat reply's stubs hold their places in the layout as skeletons.
pub(super) fn stubs_show_as_skeletons_till_filled(world: &World) -> Result<(), String> {
    let status = saambha::status::Status::new();
    status.set_task("current", "Thinking");
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let draw = |second: Component| {
        let text = Component::Text { text: "First".into() };
        status.draft("current", Some(Component::Grid { columns: 2, children: vec![text, second, Component::Skeleton] }));
        world.panel.update_status(&status.activity());
        show_listing(world, listed);
        find(&world.card, "draft").unwrap().first_child().unwrap()
    };
    let mut problems = Vec::new();
    let grid = draw(Component::Skeleton);
    let skeletons: Vec<_> = all(&grid, "ui-skeleton").iter().map(|skeleton| bounds(skeleton, &grid)).collect();
    let half = (grid.width() - theme::SPACE_S) as f32 / 2.0;
    if skeletons.len() != 2 || skeletons.iter().any(|s| (s.width() - half).abs() > 1.0 || s.height() < theme::SKELETON_HEIGHT as f32) {
        problems.push(format!("skeletons {skeletons:?} don't fill their cells of a grid {} wide", grid.width()));
    } else if skeletons[0].x() < half || skeletons[1].x() > EPSILON || skeletons[1].y() < skeletons[0].y() + skeletons[0].height() {
        problems.push(format!("skeletons {skeletons:?} aren't the second and third cells"));
    }
    walk(&grid, &world.card, &mut problems);
    let grid = draw(Component::Text { text: "Second".into() });
    if all(&grid, "ui-skeleton").len() != 1 || all(&grid, "ui-text").len() != 2 {
        problems.push("a fill didn't replace its skeleton alone".into());
    }
    world.panel.show(Some(&world.busy));
    settle(world);
    show_listing(world, listed);
    report(problems)
}

/// COMP-6: a live ref is drawn again in place, and kept, as its file changes, till the chat moves on; it
/// catches up when it's shown again.
pub(super) fn a_live_ref_follows_its_file_while_shown(world: &World) -> Result<(), String> {
    let folder = world._dir.path().join(".local/share/saambha/out");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("live.json");
    let text = |text: &str| json!({"type": "text", "text": text}).to_string();
    let rename = |json: &str| {
        std::fs::write(folder.join("next.json"), json).unwrap();
        std::fs::rename(folder.join("next.json"), &file).unwrap();
    };
    std::fs::write(&file, text("one")).unwrap();
    let reply = json!({"reply": [{"children": [{"type": "text", "text": "Beside it"}, {"id": "r", "type": "ref"}]}, {"id": "r", "path": file, "live": true}]});
    let details = reply::check(&reply.to_string(), &reply::rules(&[], &folder, std::sync::Arc::new(json_blocks::ActionRegistry::default)))?.details;

    let db = rusqlite::Connection::open(world._dir.path().join("history.sqlite3")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let id = replied(&db, &details);
    let kept = || -> String {
        let details: String = db.query_row("SELECT details FROM exchanges WHERE id = ?1", [id], |row| row.get(0)).unwrap();
        json_blocks::saved::as_text(&details)
    };
    let drawn = || all(&world.card, "ui-text").into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).collect::<Vec<_>>();
    let shows = |text: &str| drawn().iter().any(|label| label.text() == text);
    let becomes = |text: &str| {
        wait_for(|| shows(text), &format!("{text:?} to be drawn"));
        wait_for(|| kept() == format!("Beside it\n{text}"), &format!("{text:?} to be kept"));
    };
    world.panel.show(None);
    settle(world);
    let beside = drawn().into_iter().find(|label| label.text() == "Beside it").ok_or("the reply isn't drawn")?;
    becomes("one");

    std::fs::write(&file, text("two")).unwrap();
    becomes("two");
    rename(&text("three"));
    becomes("three");
    for broken in ["{", r#"{"type": "carousel"}"#, &json!({"type": "ref", "path": file}).to_string()] {
        rename(broken);
        linger();
        assert!(shows("three") && kept().ends_with("three"), "{broken} replaced the last valid snapshot");
    }
    std::fs::remove_file(&file).unwrap();
    linger();
    assert!(shows("three") && kept().ends_with("three"), "deleting the file lost its snapshot");
    rename(&text("four"));
    becomes("four");
    let mut problems = Vec::new();
    // Written over and over, as a script reporting its progress does, each shows at once, even while the
    // history can't be written: renamed onto, written whole, or by a script that keeps it open.
    linger();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let kept_open = std::cell::OnceCell::new();
    let write_open = |json: &str| {
        let open = kept_open.get_or_init(|| std::fs::File::options().write(true).open(&file).unwrap());
        std::os::unix::fs::FileExt::write_all_at(open, json.as_bytes(), 0).unwrap();
    };
    let write = |json: &str| std::fs::write(&file, json).unwrap();
    let ways = [("renamed", &rename as &dyn Fn(&str)), ("written", &write), ("kept open", &write_open)];
    for (way, write) in ways {
        for step in 0..4 {
            let (step, written) = (format!("{way} {step}"), Instant::now());
            write(&format!("{:<60}", text(&step))); // over all of the last one, where it isn't emptied first
            wait_for(|| shows(&step), &format!("{step:?} to be drawn"));
            if written.elapsed() > Duration::from_millis(300) {
                problems.push(format!("{step:?} took {:?} to show", written.elapsed()));
            }
        }
    }
    assert!(kept().ends_with("four"), "the history was written while it was locked");
    db.execute_batch("COMMIT").unwrap();
    becomes("kept open 3");
    rename(&text("four"));
    becomes("four");
    if beside.parent().is_none() || !beside.is_ancestor(&world.card) {
        problems.push("the reply was drawn again whole, not in place".into());
    }

    let conversations = all(&world.card, "conversations")[0].clone().downcast::<gtk::ListBox>().unwrap();
    let last = (0..).take_while(|row| conversations.row_at_index(*row).is_some()).last().unwrap();
    conversations.row_at_index(last).unwrap().emit_activate();
    settle(world);
    drop(beside);
    rename(&text("five"));
    linger();
    if !kept().ends_with("four") {
        problems.push("its file was still followed once the chat moved on".into());
    }
    conversations.row_at_index(0).unwrap().emit_activate();
    settle(world);
    becomes("five");

    db.execute("DELETE FROM exchanges WHERE id = ?1", [id]).unwrap();
    world.panel.show(Some(&world.busy));
    settle(world);
    show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
    report(problems)
}

/// COMP-7, COMP-8, COMP-9: what inputs, checks and choices hold shows in the message's text as it changes,
/// and goes to the skills' actions they and buttons trigger.
pub(super) fn what_is_typed_and_ticked_shows_and_reaches_actions(world: &World) -> Result<(), String> {
    let skill = world._dir.path().join("skills/jobs");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: jobs\ndescription: Jobs\nactions:\n  mark: [sh, mark.sh]\n---\n").unwrap();
    std::fs::write(skill.join("mark.sh"), "cat > next; mv next given\n").unwrap();
    let skills = std::collections::BTreeMap::from([("jobs".into(), skill.clone())]);
    let actions = std::sync::Arc::new(move || saambha::skill_actions::registry(&skills, Duration::from_secs(5)));
    let reply = json!({"reply": [
        {"children": [
            {"type": "text", "text": "Hi **$name**, ${ok} $card $board $5"},
            {"type": "stack", "direction": "horizontal", "children": [
                {"id": "name", "type": "input", "value": "Ada", "placeholder": "Your name", "action": "jobs.mark", "inputs": ["name"]},
                {"type": "button", "label": "Send it, with a label long enough that it has to wrap somewhere", "action": "jobs.mark", "tone": "good"}]},
            {"id": "cards", "type": "grid"},
            {"id": "ok", "type": "check", "done": false, "text": "Ok, $name", "action": "jobs.mark", "inputs": []},
            {"id": "board", "type": "choices", "options": ["Google", "Meta"]},
            {"type": "badge", "text": "$name!"}]},
        {"id": "cards", "children": [
            {"id": "card", "type": "card", "title": "For $name", "subtitle": "$name's", "body": "`$name`", "check": {"done": false}, "action": "jobs.mark", "inputs": ["card"],
             "children": [{"type": "input", "placeholder": "In a card"}]},
            {"type": "button", "label": "Go", "action": "jobs.mark"}]}]});
    let details = reply::check(&reply.to_string(), &reply::rules(&[], &skill, actions))?.details;
    let db = rusqlite::Connection::open(world._dir.path().join("history.sqlite3")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let id = replied(&db, &details);
    world.panel.show(None);
    settle(world);
    show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
    let shown = all(&world.card, "ui").pop().ok_or("the reply isn't drawn")?;
    let mut problems = Vec::new();
    walk(&shown, &world.card, &mut problems);

    let texts = |class: &str| all(&shown, class).into_iter().filter_map(|w| w.downcast::<gtk::Label>().ok()).map(|l| l.text().to_string()).collect::<Vec<_>>();
    let mut expect = |when: &str, name: &str, rest: &str| {
        for (class, expected) in [("ui-text", vec![format!("Hi {name}, {rest} $5"), name.to_string(), format!("Ok, {name}")]), ("ui-title", vec![format!("For {name}")]),
                                  ("ui-subtitle", vec![format!("{name}'s")]), ("ui-badge", vec![format!("{name}!")])] {
            if texts(class) != expected {
                problems.push(format!("{when}: {class} shows {:?}, not {expected:?}", texts(class)));
            }
        }
    };
    let given = || -> serde_json::Value {
        let file = skill.join("given");
        wait_for(|| file.exists(), "the action's script to run");
        let given = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        std::fs::remove_file(&file).unwrap();
        given
    };
    let entry = all(&shown, "ui-input")[0].clone().downcast::<gtk::Entry>().unwrap();
    let ticks = |i: usize| all(&shown, "ui-done")[i].clone().downcast::<gtk::CheckButton>().unwrap();
    let mut runs = Vec::new();
    expect("at first", "Ada", "false false ");
    entry.set_text("*Grace* <b> $ok");
    expect("once typed", "*Grace* <b> $ok", "false false ");
    entry.set_text("Grace");
    entry.emit_activate();
    runs.push(("Enter", given(), json!({"name": "Grace"}), "input", None));
    ticks(1).set_active(true);
    runs.push(("ticking a check", given(), json!({}), "check", Some("/done")));
    ticks(0).set_active(true);
    runs.push(("ticking a card", given(), json!({"card": true}), "card", Some("/check/done")));
    let option = first_of::<gtk::CheckButton>(&all(&shown, "ui-choices")[0]).unwrap();
    option.set_active(true);
    expect("once ticked and picked", "Grace", "true true Google");
    all(&shown, "ui-button")[0].downcast_ref::<gtk::Button>().unwrap().emit_clicked();
    runs.push(("the button", given(), json!({"name": "Grace", "ok": true, "card": true, "board": "Google"}), "button", None));
    for (what, given, inputs, source, done) in runs {
        if given["action"] != "jobs.mark" || given["inputs"] != inputs || given["source"]["type"] != source
            || done.is_some_and(|done| given["source"].pointer(done) != Some(&true.into())) {
            problems.push(format!("{what} gave the action {given}"));
        }
    }

    // An action whose skill has gone does nothing.
    std::fs::remove_dir_all(&skill).unwrap();
    entry.emit_activate();

    db.execute("DELETE FROM exchanges WHERE id = ?1", [id]).unwrap();
    world.panel.show(Some(&world.busy));
    settle(world);
    show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
    report(problems)
}

/// Adds an exchange whose reply is [details] to the conversation shown: its id.
fn replied(db: &rusqlite::Connection, details: &str) -> i64 {
    db.execute("INSERT INTO exchanges(conversation_id, asked_at, said, details)
                SELECT id, last_at + 1, 'Show it', ?1 FROM conversations WHERE session = 'current'", [details]).unwrap();
    db.last_insert_rowid()
}

/// Runs the main loop for longer than a change to a file takes to be told of and read.
fn linger() {
    let start = Instant::now();
    wait_for(|| start.elapsed() > Duration::from_millis(500), "half a second");
}
