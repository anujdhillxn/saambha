use super::*;
use super::conversations::labels_in;

const TASK: &str = "a-task-with-a-rather-long-name";

/// A world with more of everything than fits: conversations, tasks, runs of [TASK], and subtasks of the
/// newest conversation and run.
fn full_world() -> World {
    let w = world_with(|dir| {
        let exchange = |time: f64, session: String| json!({"time": time, "said": session, "reply": "ok", "session": session}).to_string();
        let sessions = |count: i32, name: &'static str, from: f64| (0..count).map(move |i| exchange(from + f64::from(i), format!("{name}{i:02}")));
        let seeded: Vec<String> = sessions(60, "chat", 1_796_200_000.0).chain(sessions(30, "run", 1_796_300_000.0))
            .chain(sessions(23, "sub", 1_796_400_000.0)).chain(sessions(12, "nested", 1_796_500_000.0)).collect();
        seed_history(&dir.join("saambha.sqlite3"), &seeded);
        let parents: serde_json::Map<_, _> = (0..23).map(|i| (format!("sub{i:02}"), json!("chat59")))
            .chain((0..12).map(|i| (format!("nested{i:02}"), json!("run29")))).collect();
        std::fs::write(dir.join("subtasks.json"), json!(parents).to_string()).unwrap();
        let database = dir.join("saambha.sqlite3");
        rusqlite::Connection::open(&database).unwrap().execute_batch(&(0..40).map(|i| format!(
            "INSERT INTO tasks(name, schedule, prompt, enabled, created_at, updated_at) VALUES ('task-{i:02}', '@daily', 'x', 0, 1.0, 1.0);")).collect::<String>()).unwrap();
        seed_runs(&database, TASK, (0..30).map(|i| format!("run{i:02}")));
    });
    show_listing(&w, true);
    settle(&w);
    allocate(&w);
    w
}

/// Lays the panel out for a screen [height] tall, and again with the rows that then fit.
fn lay_out(w: &World, height: i32) {
    w.placed.set(w.panel.fit(height));
    allocate(w);
    settle(w);
    allocate(w);
}

fn list(w: &World, section: usize) -> gtk::ListBox {
    all(&w.card, "conversations")[section].clone().downcast().unwrap()
}

fn rows(list: &gtk::ListBox) -> Vec<gtk::ListBoxRow> {
    (0..).map_while(|at| list.row_at_index(at)).collect()
}

fn click(widget: &gtk::Widget) {
    widget.downcast_ref::<gtk::Button>().unwrap().emit_clicked();
}

/// The button for more at the end of [root], as a person sees it: none once everything shows.
fn more(root: &impl IsA<gtk::Widget>) -> Option<gtk::Button> {
    let button = all(root.upcast_ref(), "show-more").pop().filter(|button| button.get_visible())?;
    assert_eq!(labels_in(&button), ["Show more…"]);
    button.downcast().ok()
}

fn scroller_of(widget: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    widget.ancestor(gtk::ScrolledWindow::static_type()).and_downcast().unwrap()
}

/// Whether what has the keyboard is [within].
fn focused(w: &World, within: &impl IsA<gtk::Widget>) -> bool {
    gtk::prelude::RootExt::focus(&w._window).is_some_and(|focus| focus == *within.upcast_ref::<gtk::Widget>() || focus.is_ancestor(within))
}

/// Checks that [list] shows as many rows as fit the height it has.
fn check_filled(list: &gtk::ListBox, problems: &mut Vec<String>) {
    let view = scroller_of(list).height();
    let height = |widget: &gtk::Widget| widget.measure(gtk::Orientation::Vertical, -1).1;
    let rows = rows(list);
    let (taken, row) = (rows.iter().map(|row| height(row.upcast_ref())).sum::<i32>() + theme::LIST_INSET, height(rows.last().unwrap().upcast_ref()));
    if (taken > view && rows.len() > 1) || taken + row <= view {
        problems.push(format!("{} rows take {taken}px of {view}px, {row}px each", rows.len()));
    }
}

/// CHAT-36, TASK-4: the sidebar's lists start with as many rows as fit, whatever their height, and each click on
/// Show more… doubles them, till all show.
pub(super) fn sidebar_lists_fill_their_height_and_grow() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
    for (section, total) in [(0, 66), (1, 41)] {
        click(&shown_children(&find(&w.card, "rail").unwrap())[section]);
        settle(&w);
        let list = list(&w, section);
        let scroller = scroller_of(&list);
        for height in [60, 500, 1048] {
            lay_out(&w, height);
            check_filled(&list, &mut problems);
            if more(&scroller).is_none() { problems.push(format!("list {section}, {height}px tall, has no button for more")); }
        }
        let first = rows(&list);
        walk(&w.card, &w.card, &mut problems);

        let button = more(&scroller).unwrap();
        button.emit_clicked();
        allocate(&w);
        let loaded = rows(&list);
        if loaded.len() != 2 * first.len() || loaded[..first.len()] != first[..] {
            problems.push(format!("list {section} went from {} rows to {}, or others", first.len(), loaded.len()));
        }
        if scroller.vadjustment().value() != 0.0 { problems.push(format!("more of list {section} scrolled it")); }
        lay_out(&w, 500);
        if rows(&list).len() != loaded.len() { problems.push(format!("shorter, {} rows show of the {} loaded", rows(&list).len(), loaded.len())); }
        lay_out(&w, 1048);

        w._window.present(); // the keyboard only moves in a window shown
        wait_for(|| w.card.is_mapped(), "the panel");
        while rows(&list).len() < total {
            let before = rows(&list).len();
            button.grab_focus();
            if !focused(&w, &button) { problems.push("the button doesn't take the keyboard".into()); }
            button.emit_clicked();
            allocate(&w);
            if rows(&list).len() != total.min(2 * before) { problems.push(format!("{} rows after {before} of {total}", rows(&list).len())); }
            if rows(&list).len() == total && !focused(&w, &rows(&list)[before - 1]) { problems.push("the keyboard left the place the button was".into()); }
        }
        w._window.set_visible(false); // or its own layout comes between those checked
        if more(&scroller).is_some() { problems.push(format!("all of list {section} shows, and the button for more")); }
        walk(&w.card, &w.card, &mut problems);
    }
    report(problems)
}

/// CHAT-8, CHAT-36: pinned conversations lead the list, their heading and the others' counted in what fits.
pub(super) fn pinned_conversations_lead_the_list() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
    w.panel.toggle_pin("chat00");
    allocate(&w);
    let list = list(&w, 0);
    let headings = || all(list.upcast_ref(), "section-label").iter().flat_map(labels_in).collect::<Vec<_>>();
    check_filled(&list, &mut problems);
    let before = rows(&list).len();
    more(&scroller_of(&list)).ok_or("  no button for more")?.emit_clicked();
    allocate(&w);
    if rows(&list).len() != 2 * before - 2 { problems.push(format!("{before} rows with the headings became {}", rows(&list).len())); }
    if headings() != ["Pinned", "Recent"] { problems.push(format!("the list has {:?}", headings())); }
    report(problems)
}

/// CHAT-19: a parent's subtasks show at once, without gathering the view again and leaving the other rows as they
/// were, the newest first, ten at first and twice as many each time more are asked for.
pub(super) fn a_conversations_subtasks_unfold_in_place() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
    w._window.present(); // the keyboard only moves in a window shown
    wait_for(|| w.card.is_mapped(), "the panel");
    let list = list(&w, 0);
    let before = rows(&list);
    let toggle = find(before[0].upcast_ref(), "accordion-toggle").ok_or("  the newest conversation has no subtask toggle")?;
    let chevron = || labels_in(&toggle)[0].clone();
    if chevron() != "▸" { problems.push(format!("folded away, the toggle shows {}", chevron())); }
    click(&toggle);
    if chevron() != "▾" { problems.push(format!("unfolded, the toggle shows {}", chevron())); }
    if !w.panel.settled() { problems.push("unfolding gathered the view again".into()); }
    let nested = || all(list.upcast_ref(), "nested");
    let unfolded = rows(&list);
    if unfolded.len() != before.len() + 11 || unfolded[0] != before[0] || unfolded[12..] != before[1..] {
        problems.push(format!("{} rows of {}, or others than the subtasks' changed", unfolded.len(), before.len()));
    }
    allocate(&w);
    walk(&w.card, &w.card, &mut problems);

    // Each opened in turn is the one its place says: the newest first.
    let opens = |at: usize| {
        rows(&list)[at].emit_activate();
        let opened = w.services.open.shown();
        settle(&w);
        opened
    };
    for (at, session) in [(1, "sub22"), (10, "sub13")] {
        let opened = opens(at);
        if opened.as_deref() != Some(session) { problems.push(format!("subtask {at} opened {opened:?}, not {session}")); }
    }
    let counts: Vec<_> = std::iter::successors(Some(nested().len()), |_| {
        let button = more(&list)?;
        button.grab_focus();
        button.emit_clicked();
        allocate(&w);
        walk(&w.card, &w.card, &mut problems);
        Some(nested().len())
    }).collect();
    if counts != [10, 20, 23] { problems.push(format!("subtasks each time: {counts:?}")); }
    if !focused(&w, &rows(&list)[20]) { problems.push("the keyboard left the place the button was".into()); }
    if rows(&list)[1..11] != unfolded[1..11] { problems.push("the subtasks shown first were drawn again".into()); }
    let last = opens(23);
    if last.as_deref() != Some("sub00") { problems.push(format!("the last subtask is {last:?}")); }

    click(&toggle);
    if chevron() != "▸" { problems.push(format!("folded away again, the toggle shows {}", chevron())); }
    if rows(&list) != before { problems.push("folded away, the list isn't as it was".into()); }
    report(problems)
}

/// TASK-3, TASK-5: a task's runs come the newest first, as many as fit the view at first, a run's subtasks ten at
/// first, and both twice as many each time more are asked for.
pub(super) fn a_tasks_runs_fill_the_view_and_grow() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
    click(&shown_children(&find(&w.card, "rail").unwrap())[1]);
    settle(&w);
    list(&w, 1).row_at_index(0).unwrap().emit_activate();
    settle(&w);
    let chat = find(&main_widget(&w), "chat").unwrap();
    let scroller = scroller_of(&chat);
    let runs = || all(&chat, "task-run").into_iter().filter(|run| !run.has_css_class("task-subtask")).collect::<Vec<_>>();
    let subtasks = || all(&chat, "task-subtask").into_iter().filter(|widget| shown_in(widget, &w.card)).count();
    for height in [500, 1048] {
        lay_out(&w, height);
        let view = scroller.height();
        let runs = runs();
        let last = runs.last().unwrap().compute_bounds(&scroller).unwrap(); // with its padding and border, which height() leaves out
        let (taken, run) = ((last.y() + last.height()) as i32 + theme::SPACE_M, last.height() as i32 + theme::SPACE_S);
        if taken > view || taken + run <= view { problems.push(format!("{} runs take {taken}px of {view}px, {run}px a run", runs.len())); }
        walk(&w.card, &w.card, &mut problems);
    }
    let first = runs();
    let counts: Vec<_> = std::iter::successors(Some(first.len()), |_| {
        more(&chat)?.emit_clicked();
        allocate(&w);
        walk(&w.card, &w.card, &mut problems);
        Some(runs().len())
    }).collect();
    let doubled: Vec<_> = std::iter::successors(Some(first.len()), |shown| (*shown < 30).then(|| 30.min(2 * shown))).collect();
    if counts.len() < 2 || counts != doubled { problems.push(format!("runs each time: {counts:?}, not {doubled:?}")); }
    if runs()[..first.len()] != first[..] { problems.push("the runs shown first were drawn again".into()); }
    if scroller.vadjustment().value() != 0.0 { problems.push("more runs scrolled the view".into()); }
    lay_out(&w, 500);
    if runs().len() != 30 { problems.push(format!("shorter, {} runs show of the 30 loaded", runs().len())); }
    lay_out(&w, 1048);

    if find(&chat, "task-subtask").is_some() { problems.push("the newest run's subtasks aren't folded away".into()); }
    click(&find(&chat, "accordion-toggle").ok_or("  the newest run, with subtasks, isn't shown")?);
    allocate(&w);
    walk(&w.card, &w.card, &mut problems);
    if scroller.vadjustment().value() != 0.0 { problems.push("unfolding scrolled the view".into()); }
    let before = subtasks();
    let button = find(&chat, "show-more").unwrap();
    click(&button);
    if (before, subtasks(), button.get_visible()) != (10, 12, false) { problems.push(format!("{before} subtasks, then {}", subtasks())); }
    click(&all(&chat, "task-subtask")[11]);
    if w.services.open.shown().as_deref() != Some("nested00") { problems.push(format!("the last subtask is {:?}", w.services.open.shown())); }
    settle(&w);
    report(problems)
}

/// CHAT-8: a row's menu is built once it's opened, not with the row, and opens again once closed.
pub(super) fn a_rows_menu_is_built_when_opened() -> Result<(), String> {
    let w = full_world();
    w._window.present();
    wait_for(|| w.card.is_mapped(), "the panel");
    let list = list(&w, 0);
    if first_of::<gtk::Popover>(list.upcast_ref()).is_some() { return Err("  a menu is built before any is opened".into()); }
    let row = list.row_at_index(1).unwrap();
    let menu = find(row.upcast_ref(), "row-menu").unwrap();
    click(&menu);
    let popover = first_of::<gtk::Popover>(&menu).ok_or("  clicked, it opens no menu")?;
    wait_for(|| popover.is_mapped(), "the row's menu");
    let items = all(&menu, "item").iter().map(|item| labels_in(item).join("")).collect::<Vec<_>>();
    if items != ["Pin", "Branch", "Delete"] { return Err(format!("  the menu offers {items:?}")); }
    let built = rows(&list).iter().filter(|row| first_of::<gtk::Popover>(row.upcast_ref()).is_some()).count();
    if built != 1 { return Err(format!("  {built} menus are built, with one opened")); }
    popover.popdown();
    wait_for(|| !popover.is_mapped(), "the row's menu to close");
    click(&menu);
    wait_for(|| popover.is_mapped(), "the row's menu again");
    Ok(())
}
