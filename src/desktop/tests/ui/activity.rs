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
            steps: vec![Step { note: false, what: "bash: cargo test".into(), done: false }],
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
            steps: vec![Step { note: false, what: "skill spotify".into(), done: true }],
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

/// CHAT-34: A live note wraps without widening the conversation.
pub(super) fn long_intermediate_notes_wrap_inside_the_conversation(world: &World) -> Result<(), String> {
    let width = main_side(world).width();
    let what = "I'm checking the output of the command. ".repeat(20);
    world.panel.show(Some(&Activity {
        working: vec![Work {
            conversation: "current".into(),
            task: "Thinking".into(),
            steps: vec![Step { note: true, what: what.clone(), done: true }],
        }],
        ..Activity::default()
    }));
    wait_for(|| world.panel.settled(), "live note to show");
    show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());

    let label = all(&world.card, "steps").iter()
        .flat_map(shown_children)
        .filter_map(|row| row.downcast::<gtk::Label>().ok())
        .find(|label| label.label().as_str() == what)
        .ok_or("missing live note")?;
    let note = bounds(&label, &main_widget(world));
    let lines = label.layout().line_count();
    world.panel.show(Some(&world.busy));
    wait_for(|| world.panel.settled(), "busy state restored");
    if note.x() < -EPSILON || note.x() + note.width() > width + EPSILON || lines < 2 {
        return Err(format!("live note at {note:?} didn't wrap within conversation width {width}"));
    }
    Ok(())
}
