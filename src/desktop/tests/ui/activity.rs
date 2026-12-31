use super::*;

/// Each conversation running has a mark on the right end of its sidebar entry, that stops it.
pub(super) fn running_conversations_are_marked_on_the_right(world: &World) -> Result<(), String> {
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
pub(super) fn stop_shows_only_in_the_commands_conversation(world: &World) -> Result<(), String> {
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
pub(super) fn watched_commands_show_with_per_watch_stop_without_main_stop(world: &World) -> Result<(), String> {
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
pub(super) fn activity_waits_for_conversation_switch(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let conversations = all(&world.card, "conversations")[0].clone().downcast::<gtk::ListBox>().unwrap();
    // what's working and watched, not a reply's folded steps
    let steps_shown = || all(&world.card, "steps").iter().filter(|w| w.is::<gtk::Box>() && w.get_visible()).count();
    let stop_visible = || button(&world.card, "Stop").is_some_and(|b| b.get_visible());
    let active_in_current = Activity {
        working: vec![Work {
            conversation: "current".into(),
            task: "Working".into(),
            steps: vec![Step { note: false, command: None, what: "bash: cargo test".into(), done: false }],
        }],
        watching: vec![Watching { id: 1, conversation: "current".into(), command: "gh pr checks --watch".into() }],
        ..Activity::default()
    };

    conversations.row_at_index(1).unwrap().emit_activate();
    world.panel.show(Some(&active_in_current));
    wait_for(|| world.panel.settled(), "idle conversation to show");
    if steps_shown() > 0 || stop_visible() {
        problems.push("  idle conversation showed activity belonging to another conversation".into());
    }

    conversations.row_at_index(0).unwrap().emit_activate();
    if steps_shown() > 0 || stop_visible() {
        problems.push("  target conversation's activity appeared before its messages loaded".into());
    }

    world.panel.show(Some(&active_in_current));
    if steps_shown() > 0 || stop_visible() {
        problems.push("  status update painted target conversation's activity before its messages loaded".into());
    }

    wait_for(|| world.panel.settled(), "target conversation to show");
    let boxes = steps_shown();
    if boxes != 2 || !stop_visible() {
        problems.push(format!("  after switch settled: expected 2 visible activity boxes and Stop, got {boxes} boxes and stop={}", stop_visible()));
    }

    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    report(problems)
}

/// Send, Stop and Pause (all shown: a reply is being spoken) are the same size.
pub(super) fn send_stop_and_pause_are_one_size(world: &World) -> Result<(), String> {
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
pub(super) fn the_steps_show_as_they_run_then_fold_away(world: &World) -> Result<(), String> {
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
pub(super) fn thinking_indicator_shows_while_working_without_active_step(world: &World) -> Result<(), String> {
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
            steps: vec![Step { note: false, command: None, what: "skill spotify".into(), done: true }],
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

pub(super) fn live_draft_stays_visible(world: &World) -> Result<(), String> {
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map");
    let result = check_draft_updates(world);
    world.panel.update_status(&world.busy);
    wait_for(|| world.panel.settled(), "history restored after streaming");
    world._window.set_visible(false);
    result
}

fn check_draft_updates(world: &World) -> Result<(), String> {
    use json_blocks::Component;

    let status = saambha::status::Status::new();
    let show = |text: &str| -> Result<gtk::Box, String> {
        status.draft("current", Some(Component::Text { text: text.into() }));
        world.panel.update_status(&status.activity());
        let draft = find(&world.card, "draft").ok_or("missing .draft")?.downcast::<gtk::Box>().unwrap();
        if draft.prev_sibling().unwrap().get_visible() {
            return Err("idle activity still visible above draft".into());
        }
        if draft.orientation() != gtk::Orientation::Vertical || !draft.is_sensitive() || !draft.is_mapped() {
            return Err("draft isn't vertical, sensitive and mapped".into());
        }
        let label = find(draft.upcast_ref(), "ui-text").unwrap().downcast::<gtk::Label>().unwrap();
        wait_for(|| label.width() > 0 && label.height() > 0, "draft layout");
        if label.text() != text || !label.is_mapped() {
            return Err(format!("draft didn't show {text}"));
        }

        let live = crate::painted_alpha(&label);
        // Render the same reply text outside the draft, without the entry animation.
        let chat = draft.parent().unwrap().downcast::<gtk::Box>().unwrap();
        let reference = gtk::Label::builder().label(text).css_classes(["ui-text"]).xalign(0.0).build();
        chat.append(&reference);
        wait_for(|| reference.width() > 0 && reference.height() > 0, "reference reply layout");
        let full = crate::painted_alpha(&reference);
        chat.remove(&reference);
        if full == 0 || live < full {
            return Err(format!("draft text alpha {live}, reference {full}: {text}"));
        }
        Ok(draft)
    };

    status.set_task("current", "Thinking");
    let interrupted = show("Interrupted run")?;
    status.draft("current", None);
    // Only deliver the coalesced snapshot, after saving the error or stop message.
    status.finish("current", true);
    world.panel.update_status(&status.activity());
    if interrupted.is_mapped() {
        return Err("draft remained after failure or stop".into());
    }

    status.set_task("current", "Thinking");
    let rejected = show("Invalid reply")?;
    status.draft("current", None);
    world.panel.update_status(&status.activity());
    if rejected.is_mapped() {
        return Err("draft remained during validation retry".into());
    }

    let steps = rejected.prev_sibling().unwrap();
    if !steps.is_mapped() || labels_in(&steps) != ["Thinking"] {
        return Err("Thinking didn't return during validation retry".into());
    }

    let db = rusqlite::Connection::open(world._dir.path().join("saambha.sqlite3")).unwrap();
    db.execute("INSERT INTO exchanges(conversation_id, asked_at, said)
                SELECT id, last_at + 1, 'Stream a reply' FROM conversations WHERE session = 'current'", []).unwrap();
    let id = db.last_insert_rowid();
    world.panel.show(Some(&status.activity()));
    wait_for(|| world.panel.settled(), "pending command");

    show("Streaming")?;
    let draft = show("Streaming a reply")?;
    let live = find(draft.upcast_ref(), "ui-text").unwrap().downcast::<gtk::Label>().unwrap();
    let full = crate::painted_alpha(&live);
    let chat = draft.parent().unwrap();
    let y = bounds(&live, &chat).y();
    let details = json!({"type": "text", "text": live.text().as_str()}).to_string();
    db.execute("UPDATE exchanges SET details = ?1 WHERE id = ?2", (&details, id)).unwrap();
    status.finish("current", true);
    world.panel.update_status(&status.activity());
    let held = live.is_mapped() && crate::painted_alpha(&live) == full;
    wait_for(|| world.panel.settled(), "saved reply");
    let swapped = !live.is_mapped();
    let saved = all(&world.card, "ui-text").into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
        .find(|label| label.text() == live.text() && label != &live);
    db.execute("DELETE FROM exchanges WHERE id = ?1", [id]).unwrap();
    let saved = saved.ok_or("missing saved reply")?;
    wait_for(|| saved.width() > 0 && saved.height() > 0, "saved reply layout");
    let saved_y = bounds(&saved, &chat).y();
    if saved_y != y {
        return Err(format!("reply moved vertically from {y} to {saved_y}"));
    }
    if !held || !swapped || !saved.is_mapped() || crate::painted_alpha(&saved) != full {
        return Err("draft didn't swap directly to a fully opaque saved reply".into());
    }
    Ok(())
}

fn show_steps(world: &World, steps: Vec<Step>) {
    world.panel.update_status(&Activity {
        working: vec![Work { conversation: "current".into(), task: "Thinking".into(), steps }],
        ..Activity::default()
    });
    wait_for(|| world.panel.settled(), "live activity to show");
}

fn live_text(world: &World, what: &str) -> gtk::Label {
    let live = all(&world.card, "steps").into_iter().filter(|steps| !steps.is::<gtk::Expander>());
    live.flat_map(|steps| std::iter::successors(steps.first_child(), |row| row.next_sibling()))
        .filter_map(|row| first_of::<gtk::Label>(&row))
        .find(|label| label.label() == what).unwrap_or_else(|| panic!("no live {what:?}"))
}

/// The row [text], one of its lines, is in.
fn row_of(text: &gtk::Label) -> gtk::Widget {
    text.parent().and_then(|faded| faded.parent()).expect("a row")
}

/// The row's *Copy* button, if it shows.
fn copy_in(row: &gtk::Widget) -> Option<gtk::Button> {
    button(row, "Copy").filter(|copy| copy.is_mapped()).and_downcast()
}

fn copied(text: &gtk::Label) -> String {
    glib::MainContext::default().block_on(text.clipboard().read_text_future()).unwrap().unwrap().into()
}

fn step(what: &str, command: Option<&str>, done: bool) -> Step {
    Step { note: false, what: what.into(), command: command.map(Into::into), done }
}

fn note(what: &str) -> Step {
    Step { note: true, what: what.into(), command: None, done: true }
}

/// CHAT-44: long lines, live and in a reply's steps, stay one line each and fade out before the room for *Copy*, on
/// their own, as wide as the conversation leaves them.
pub(super) fn long_activity_lines_fade_unwrapped(world: &World) -> Result<(), String> {
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map"); // it's painted only then
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    show_listing(world, listed);
    let width = main_side(world).width();
    let long = "x".repeat(300);
    let (path, said) = (format!("read: /{}", "unbroken".repeat(40)), format!("Short\n{long}\nShort"));
    show_steps(world, vec![note(&said), step(&path, None, false)]);
    show_listing(world, listed);
    let mut problems = Vec::new();
    if main_side(world).width() != width {
        problems.push(format!("the conversation went from {width} to {} wide", main_side(world).width()));
    }
    for (what, lines) in [(&said, 3), (&path, 1)] {
        let label = live_text(world, what);
        let layout = label.layout();
        if !label.is_selectable() || layout.line_count() != lines || layout.is_ellipsized() {
            problems.push(format!("{what:?} isn't {lines} whole, selectable lines"));
        }
        let faded = label.parent().unwrap();
        let (text, copy) = (bounds(&faded, &world.card), bounds(&row_of(&label).last_child().unwrap(), &world.card));
        if (copy.x() - text.x() - text.width() - theme::GAP as f32).abs() > EPSILON {
            problems.push(format!("{what:?} doesn't end a gap before the room for Copy: {text:?}, {copy:?}"));
        }
        let edge = faded.width() - 3;
        for line in 0..lines {
            let height = faded.height() / lines;
            let (start, end) = (painted(&faded, 0..edge / 2, line * height, height), painted(&faded, edge..edge + 3, line * height, height));
            if start < 150 || end > 40 {
                problems.push(format!("line {line} of {what:?} is painted {start} at its start and {end} at its end"));
            }
        }
    }
    walk(&world.card, &world.card, &mut problems);
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    world._window.set_visible(false);
    report(problems)
}

/// The most opaque [widget] paints in the [columns] of the [height] rows from [top].
fn painted(widget: &gtk::Widget, columns: std::ops::Range<i32>, top: i32, height: i32) -> u8 {
    let snapshot = gtk::Snapshot::new();
    widget.parent().unwrap().snapshot_child(widget, &snapshot);
    let at = widget.compute_point(&widget.parent().unwrap(), &graphene::Point::zero()).unwrap();
    let mut pixels = gtk::cairo::ImageSurface::create(gtk::cairo::Format::A8, columns.len() as i32, height).unwrap();
    {
        let context = gtk::cairo::Context::new(&pixels).unwrap();
        context.translate(-f64::from(at.x()) - f64::from(columns.start), -f64::from(at.y()) - f64::from(top));
        snapshot.to_node().unwrap().draw(&context);
    }
    pixels.data().unwrap().iter().copied().max().unwrap()
}

/// CHAT-44: pointing at a row, live or of a reply's steps, shows its *Copy* without moving anything, which copies its
/// whole command, or else its text.
pub(super) fn a_rows_copy_copies_it_whole(world: &World) -> Result<(), String> {
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map");
    if !saambha::ui::x11::is_x11(&world._window) { return Ok(()) }
    let away = find(&world.card, "header").unwrap();
    let whole = "cat <<EOF > a\nb\nEOF\n";
    let said = format!("First\n{}", "x".repeat(300));
    let check = |row: &gtk::Widget, copies: &str| {
        point_at(&away);
        wait_for(|| copy_in(row).is_none(), "Copy to go");
        let places = || shown_children(row).iter().map(|part| show(&bounds(part, row))).collect::<Vec<_>>();
        let (before, height) = (places(), row.height());
        point_at(row);
        wait_for(|| copy_in(row).is_some(), "Copy");
        run_for(Duration::from_millis(50));
        let copy = copy_in(row).unwrap();
        assert_eq!((&places()[..before.len()], row.height()), (&before[..], height), "Copy moves its row");
        assert!(within(&bounds(&copy, row), &bounds(row, row)), "Copy pokes out of its row");
        point_at(&copy);
        run_for(Duration::from_millis(600));
        assert!(copy.is_mapped(), "Copy goes as it's pointed at");
        copy.emit_clicked();
        assert_eq!(copied(&first_of(row).unwrap()), copies);
    };
    show_steps(world, vec![note(&said), step("Bash: Write a", Some(whole), true)]);
    world.panel.focus(); // off the rows, whose Copy it'd show
    run_for(Duration::from_millis(100));
    check(&row_of(&live_text(world, &said)), &said);
    check(&row_of(&live_text(world, "Bash: Write a")), whole);

    let label = live_text(world, &said);
    point_at(&away);
    label.grab_focus();
    wait_for(|| copy_in(&row_of(&label)).is_some(), "Copy, by keyboard");
    assert!(copy_in(&row_of(&label)).unwrap().is_focusable());
    label.select_region(0, 0);
    world.panel.focus();

    // The steps of the reply on top, one kept with its command and one without.
    show_steps(world, Vec::new());
    scroll_to_the_top(world);
    let taken = all(&world.card, "steps").into_iter().find_map(|steps| steps.downcast::<gtk::Expander>().ok()).unwrap();
    taken.set_expanded(true);
    wait_for(|| taken.child().is_some_and(|list| list.is_mapped() && list.height() > 0), "the steps taken");
    let chat = find(&main_widget(world), "chat").unwrap();
    let view = chat.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap();
    view.vadjustment().set_value(f64::from(bounds(&taken, &chat).y()));
    run_for(Duration::from_millis(300));
    let rows = shown_children(&taken.child().unwrap());
    check(&rows[0], "skill spotify");
    check(&rows[1], TAKEN_COMMAND);
    let text = first_of::<gtk::Label>(&rows[1]).unwrap();
    point_at(&text);
    let command = || rows[1].last_child().and_downcast::<gtk::Popover>().filter(|popover| popover.is_mapped()).and_then(|popover| first_of::<gtk::Label>(popover.upcast_ref()));
    wait_for(|| command().is_some(), "the command of a step taken");
    assert_eq!(command().unwrap().label(), TAKEN_COMMAND);
    point_at(&away);
    wait_for(|| command().is_none(), "the command to go");
    taken.set_expanded(false);
    run_for(Duration::from_millis(300));
    view.vadjustment().set_value(view.vadjustment().upper()); // back to what's live
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    Ok(())
}

// CHAT-5
pub(super) fn selections_outlast_activity_updates(world: &World) -> Result<(), String> {
    // Only one text is selected at a time, as each selection is the display's.
    show_steps(world, vec![note("Checking")]);
    live_text(world, "Checking").select_region(2, 6);
    show_steps(world, vec![note("Checking files")]);
    assert_eq!(live_text(world, "Checking files").selection_bounds(), Some((2, 6)), "a note's, as it grows");
    live_text(world, "Thinking").select_region(0, 5);
    show_steps(world, vec![note("Checking files"), note("Found")]);
    assert_eq!(live_text(world, "Thinking").selection_bounds(), Some((0, 5)), "the task's, as a note comes above it");
    show_steps(world, vec![note("Checking files"), note("Found"), step("read: a", None, false)]);
    live_text(world, "read: a").select_region(0, 4);
    show_steps(world, vec![note("Checking files"), note("Found"), step("read: a", None, true), step("read: b", None, false)]);
    assert_eq!(live_text(world, "read: a").selection_bounds(), Some((0, 4)), "a step's, as it's done");
    let row = row_of(&live_text(world, "read: a"));
    assert!(find(&row, "done").is_some() && find(&row, "working").is_none() && row.observe_children().n_items() == 3);
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    Ok(())
}

/// Moves the pointer to the middle of [widget], as a hand would.
fn point_at(widget: &impl IsA<gtk::Widget>) {
    point_within(widget, 0.5);
}

/// Moves the pointer to [across] of [widget]'s width, in the middle of its height.
fn point_within(widget: &impl IsA<gtk::Widget>, across: f32) {
    use gdk4_x11::{X11Display, X11Surface, x11::xlib};

    let native = widget.native().unwrap();
    let surface = native.surface().unwrap();
    let (left, top) = native.surface_transform();
    let at = widget.compute_point(&native, &graphene::Point::new(widget.width() as f32 * across, widget.height() as f32 / 2.0)).unwrap();
    let display = surface.display().downcast::<X11Display>().unwrap();
    let window = surface.downcast::<X11Surface>().unwrap().xid();
    let x = xlib::Xlib::open().unwrap();
    // SAFETY: the display and the mapped window are live.
    unsafe {
        for nudge in [1, 0] { // moving even if it's there
            (x.XWarpPointer)(display.xdisplay(), 0, window, 0, 0, 0, 0, at.x() as i32 + left as i32 + nudge, at.y() as i32 + top as i32);
        }
        (x.XFlush)(display.xdisplay());
    }
}

fn run_for(time: Duration) {
    let start = Instant::now();
    while start.elapsed() < time {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
}

// CHAT-5
pub(super) fn a_note_grows_under_a_drag_either_way(world: &World) -> Result<(), String> {
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map");
    if !saambha::ui::x11::is_x11(&world._window) { return Ok(()) }
    for (across, moved) in [(0.0, (3, 6)), (1.0, (2, 7))] {
        show_steps(world, vec![note("Checking")]);
        run_for(Duration::from_millis(100));
        let said = live_text(world, "Checking");
        point_within(&said, across);
        said.select_region(2, 6);
        show_steps(world, vec![note("Checking files")]);
        said.emit_move_cursor(gtk::MovementStep::VisualPositions, 1, true);
        assert_eq!(said.selection_bounds(), Some(moved), "the end by the pointer isn't the one that moves");
    }
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    Ok(())
}

// CHAT-5
pub(super) fn a_command_shows_whole_on_hover_till_done_with(world: &World) -> Result<(), String> {
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map");
    if !saambha::ui::x11::is_x11(&world._window) { return Ok(()) }
    let away = find(&world.card, "header").unwrap(); // clear of where the command shows
    point_at(&away);
    let whole = format!("cat <<EOF > a\n{}\nEOF", "unbroken".repeat(40));
    let steps = |done| vec![step("Bash: Write a", Some(&whole), done), step("Bash: Build", Some("make"), true), step("read: b", None, done)];
    show_steps(world, steps(false));
    run_for(Duration::from_millis(500));
    let described = live_text(world, "Bash: Write a");
    let command = |of: &gtk::Label| {
        row_of(of).last_child().and_downcast::<gtk::Popover>().filter(|popover| popover.is_mapped()).and_then(|popover| first_of::<gtk::Label>(popover.upcast_ref()))
    };
    assert!(command(&described).is_none(), "shown before it's pointed at");

    point_at(&described);
    wait_for(|| command(&described).is_some(), "the command");
    let text = command(&described).unwrap();
    assert_eq!(text.label(), whole);
    wait_for(|| text.width() > 0, "the command's layout");
    assert!(text.is_selectable() && text.layout().line_count() == 3, "the command is wrapped");
    let faded = text.parent().unwrap();
    assert!(faded.width() <= row_of(&described).width() && text.width() > faded.width(), "the command is {} wide in {}", text.width(), faded.width());
    let shown_height = text.ancestor(gtk::ScrolledWindow::static_type()).unwrap().height();
    assert!(shown_height >= text.height().min(theme::MODEL_LIST_HEIGHT), "{shown_height} of {} shown", text.height());

    point_at(&faded);
    run_for(Duration::from_millis(600));
    assert!(command(&described).is_some(), "gone as the pointer moves onto it");
    text.select_region(0, 14);
    show_steps(world, steps(true));
    point_at(&away);
    run_for(Duration::from_millis(600));
    assert!(command(&described).is_some(), "gone while some of it is selected");
    assert_eq!(text.selection_bounds(), Some((0, 14)));
    text.emit_copy_clipboard();
    assert_eq!(copied(&text), "cat <<EOF > a\n");

    let other = live_text(world, "Bash: Build");
    // The first command may cover the other's description, so it's put away first.
    text.select_region(0, 0);
    point_at(&away);
    wait_for(|| command(&described).is_none(), "the command to go");
    point_at(&other);
    wait_for(|| command(&other).is_some(), "the other command");
    show_steps(world, Vec::new());
    assert!(other.parent().and_then(|faded| faded.parent()).and_then(|row| row.parent()).is_none(), "its row outlives its run");
    point_at(&away);
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    Ok(())
}
