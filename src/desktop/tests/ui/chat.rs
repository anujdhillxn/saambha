use super::*;

/// A long conversation opens with only its latest exchanges; scrolled up to the top, the ones before
/// come in, above what's in view, which stays where it was, till all are there.
pub(super) fn a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up(world: &World) -> Result<(), String> {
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
    let old = find(&main_widget(world), "chat").unwrap().downgrade();
    let rows: Vec<_> = all(&world.card, "said").iter().map(|w| w.downgrade()).collect();
    open(0);
    wait_for(|| old.upgrade().is_none() && rows.iter().all(|row| row.upgrade().is_none()), "the previous conversation and its rows to be released");
    report(problems)
}

/// Clearing a tall list of live steps and settling into the reply leaves the chat scrolled to the
/// bottom, without aborting when the chat shrinks first; scrolling up afterwards stays where left.
pub(super) fn a_new_reply_after_many_steps_scrolls_to_the_end(world: &World) -> Result<(), String> {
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
            steps: (0..60).map(|i| Step { note: false, command: None, what: format!("bash: step {i}"), done: i < 59 }).collect(),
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
pub(super) fn new_messages_append_in_place_and_scroll_to_the_end(world: &World) -> Result<(), String> {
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
    let history = rusqlite::Connection::open(world._dir.path().join("saambha.sqlite3")).unwrap();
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
pub(super) fn messages_can_be_copied(world: &World) -> Result<(), String> {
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

pub(super) fn the_auto_compact_mark_is_dragged_along_the_context_bar(world: &World) -> Result<(), String> {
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

    // MODEL-3: a model with a threshold of its own has the mark there, and takes what it's dragged to.
    let harnesses = &world.services.harnesses;
    let pair = harnesses.picks(Some("current")).pair();
    harnesses.update_properties(&pair, |properties| properties.auto_compact = Some(0.5));
    let shown = || {
        // A drag ends once the main loop is next idle.
        let idle = Rc::new(Cell::new(false));
        glib::idle_add_local_once(glib::clone!(#[strong] idle, move || idle.set(true)));
        wait_for(|| idle.get(), "the drag to end");
        world.panel.show(None);
        wait_for(|| world.panel.settled(), "the panel to show");
    };
    shown();
    if !tip().contains("Compacted past 50%") {
        problems.push(format!("with 50% set for the model, the tip says {:?}", tip()));
    }
    drag_mark(&bar, width * 0.5, -width * 0.2);
    let own = harnesses.properties(&pair).auto_compact;
    if own.is_none_or(|own| (own - 0.30).abs() > 0.01) || kept().is_none_or(|kept| (kept - 0.75).abs() > 0.01) {
        problems.push(format!("dragged to 30%, the model's is {own:?} and the global one {:?}", kept()));
    }
    harnesses.update_properties(&pair, |properties| properties.auto_compact = None);
    shown();
    report(problems)
}
