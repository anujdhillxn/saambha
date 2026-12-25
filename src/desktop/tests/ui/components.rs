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
    let details = reply::check(&reply.to_string(), &reply::rules(&[], &folder))?.details;

    let db = rusqlite::Connection::open(world._dir.path().join("history.sqlite3")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute("INSERT INTO exchanges(conversation_id, asked_at, said, details)
                SELECT id, last_at + 1, 'Follow it', ?1 FROM conversations WHERE session = 'current'", [&details]).unwrap();
    let id = db.last_insert_rowid();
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

/// Runs the main loop for longer than a change to a file takes to be told of and read.
fn linger() {
    let start = Instant::now();
    wait_for(|| start.elapsed() > Duration::from_millis(500), "half a second");
}
