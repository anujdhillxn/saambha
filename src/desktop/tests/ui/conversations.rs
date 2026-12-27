use super::*;

/// CHAT-7: Generic floating toast overlay shows above the footer, replaces an active toast after
/// running its dismiss callback, and hides on dismiss.
pub(super) fn toast_overlay_shows_replaces_and_dismisses(w: &World) -> Result<(), String> {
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
pub(super) fn pin_and_unpin_conversations(w: &World) -> Result<(), String> {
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

/// CHAT-6, CHAT-8, CHAT-9, CHAT-19: no menu in the header; a row's menu sits right of its subtask toggle and as
/// tall, its icon on the centre line of the toggle and the time; the open conversation's row menu Pins, Unpins and
/// Deletes it, with Undo, and the delete is kept once Saambha exits with its toast still up.
pub(super) fn a_rows_menu_pins_and_deletes_its_conversation() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = world(); // its own, as it deletes the conversation open
    show_listing(&w, true);
    settle(&w);
    if button(&find(&w.card, "header").unwrap(), "Menu").is_some() {
        problems.push("  the header has a menu".into());
    }
    let list = || all(&w.card, "conversations")[0].clone().downcast::<gtk::ListBox>().unwrap();
    let lists = || all(&w.card, "conversations").into_iter().map(|widget| {
        let list = widget.downcast::<gtk::ListBox>().unwrap();
        (list.clone(), list.row_at_index(0), list.selected_row())
    }).collect::<Vec<_>>();
    let before = lists();
    w.panel.show(None);
    settle(&w);
    if lists() != before { problems.push("unchanged sidebar lists lost their rows or selection".into()); }
    for row in (0..).map_while(|n| list().row_at_index(n)) {
        let menus = all(row.upcast_ref(), "row-menu");
        let tips: Vec<Option<String>> = menus.iter().map(|b| b.tooltip_text().map(Into::into)).collect();
        let nested = row.child().is_some_and(|c| c.has_css_class("nested"));
        let expected: Vec<Option<String>> = if nested || row.has_css_class("section-heading") { vec![] } else { vec![Some("Conversation menu".into())] };
        if tips != expected {
            problems.push(format!("  row {} has menus with tooltips {tips:?}, not {expected:?}", row.index()));
        }
        if let Some(menu) = menus.first() {
            let toggle = find(row.upcast_ref(), "accordion-toggle");
            let controls: Vec<_> = toggle.iter().chain([menu]).map(|control| (control, control.is_visible())).collect();
            // Measured at the row's width rather than laid out again, so the card is laid out once.
            let height_with = |revealed: bool| {
                controls.iter().for_each(|(control, _)| control.set_visible(revealed));
                row.measure(gtk::Orientation::Vertical, row.width()).1
            };
            let (hidden, revealed) = (height_with(false), height_with(true));
            if hidden != revealed {
                problems.push(format!("  row {} is {hidden}px tall with its menu and toggle hidden, {revealed}px shown", row.index()));
            }
            let (width, height) = w.laid_out.get();
            w.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
            let centre = |widget: &gtk::Widget| {
                let bounds = bounds(widget, &w.card);
                bounds.y() + bounds.height() / 2.0
            };
            let (time, glyph) = (find(row.upcast_ref(), "when").unwrap(), menu.first_child().unwrap());
            let middle = centre(&time.parent().unwrap());
            // An icon draws from the top of its box, so stretched it would be off centre with its box still on it.
            if glyph.height() != theme::ICON {
                problems.push(format!("  row {}'s menu icon is stretched to {}px, not {}", row.index(), glyph.height(), theme::ICON));
            }
            for item in [&time, menu, &glyph].into_iter().chain(&toggle) {
                if (centre(item) - middle).abs() > EPSILON {
                    problems.push(format!("  row {}'s {} is centred at {}, its second line at {middle}", row.index(), name(item), centre(item)));
                }
            }
            if let Some(toggle) = &toggle {
                let (m, t) = (bounds(menu, &w.card), bounds(toggle, &w.card));
                if m.height() != t.height() || centre(menu) != centre(toggle) || m.x() < t.x() + t.width() {
                    problems.push(format!("  row {}'s menu {} isn't right of its subtask toggle {}, as tall and on its centre line", row.index(), show(&m), show(&t)));
                }
            }
            controls.iter().for_each(|(control, shown)| control.set_visible(*shown));
        }
    }
    let click = |tooltip: &str| {
        let Some(row) = list().selected_row() else { return false };
        find(row.upcast_ref(), "row-menu").and_downcast::<gtk::Button>().unwrap().emit_clicked();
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
    let history = rusqlite::Connection::open(w._dir.path().join("saambha.sqlite3")).unwrap();
    let kept: i64 = history.query_row("SELECT count(*) FROM conversations WHERE session = 'current'", [], |row| row.get(0)).unwrap();
    if kept != 0 {
        problems.push("  exiting with the toast up didn't erase the conversation".into());
    }
    report(problems)
}

/// CHAT-35: Search and Show sit in the Conversations header; the input opens under it, on the rows' sides, and
/// what's listed follows it and the menu's checkboxes, laid out as cleanly as the whole list.
pub(super) fn conversations_are_searched_and_shown_by_category() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = world(); // its own, as it gives an artifact conversations
    let artifact = w.services.draft_artifact("a", "Alpha", "", json!({"type": "text", "text": "a"}), json!({})).unwrap();
    w.services.save_artifact(&artifact).unwrap();
    let owned = w.services.chats_of_artifact("a").selected;
    w.services.history.asked("chart the budget", false, &owned);
    w.panel.show(None);
    settle(&w);
    show_listing(&w, true);

    let sidebar = find(&w.card, "sidebar").unwrap();
    let bar = all(&sidebar, "bar").into_iter().find(|bar| shown_in(bar, &w.card)).unwrap();
    let list = all(&sidebar, "conversations")[0].clone().downcast::<gtk::ListBox>().unwrap();
    let entry = first_of::<gtk::SearchEntry>(&sidebar).unwrap();
    let named = |name: &str| button(&bar, name).unwrap_or_else(|| panic!("no {name} in the header")).downcast::<gtk::Button>().unwrap();
    let (search, show_button) = (named("Search"), named("Show"));
    let menu = first_of::<gtk::Popover>(show_button.upcast_ref()).unwrap();
    let checks: Vec<gtk::CheckButton> = all(menu.upcast_ref(), "item").into_iter().map(|item| item.downcast().unwrap()).collect();
    let rows = || (0..).map_while(|at| list.row_at_index(at)).collect::<Vec<_>>();
    // Drawn titles aren't labels to read, so each row is told by the conversation it opens.
    let sessions = || rows().iter().map(|row| {
        row.emit_activate();
        settle(&w);
        w.services.open.shown().unwrap()
    }).collect::<Vec<_>>();
    let says_none = || all(list.upcast_ref(), "empty").iter().any(|label| shown_in(label, &w.card) && labels_in(label) == ["No matching conversations"]);
    let check = |what: &str, problems: &mut Vec<String>| {
        show_listing(&w, true);
        walk(&w.card, &w.card, problems);
        for check in [the_panel_is_the_size_its_placement_assumes, the_conversation_keeps_its_width, each_headers_items_share_its_centre_line,
                      each_headers_items_are_evenly_spaced] {
            problems.extend(check(&w).err().map(|why| format!("{what}: {why}")));
        }
    };
    let mut expect = |what: &str, found: Vec<String>, expected: &[&str]| {
        if found != expected { problems.push(format!("{what}: lists {found:?}, not {expected:?}")); }
        check(what, &mut problems);
    };

    let everything = ["current", "earlier", "long"];
    let buttons: Vec<String> = shown_children(&bar).iter().filter_map(|item| item.tooltip_text()).map(Into::into).collect();
    assert_eq!(buttons, ["Search", "Show", "New conversation"]);
    assert!(!entry.get_visible());
    expect("by default", sessions(), &everything);

    search.emit_clicked();
    let focus = gtk::prelude::RootExt::focus(&w._window).expect("something has the focus");
    assert!(entry.get_visible() && focus.is_ancestor(&entry), "the input doesn't take the focus");
    expect("searching for nothing yet", sessions(), &everything);
    let (header, input, first) = (bounds(&bar, &w.card), bounds(&entry, &w.card), bounds(&rows()[0], &w.card));
    let under = |above: &graphene::Rect, below: &graphene::Rect| above.y() + above.height() <= below.y() + EPSILON;
    assert!(under(&header, &input) && under(&input, &first), "header {}, input {}, first row {}", show(&header), show(&input), show(&first));
    assert!((input.x() - first.x()).abs() <= EPSILON && (input.width() - first.width()).abs() <= EPSILON,
            "the input {} isn't on the sides of the rows {}", show(&input), show(&first));

    entry.set_text("GIT merge");
    expect("by title", sessions(), &["earlier"]);
    entry.set_text("opening HOURS");
    expect("by a subtask's title", sessions(), &["current"]);
    entry.set_text("nowhere");
    expect("by what's in none", sessions(), &[]);
    assert!(says_none());
    entry.emit_by_name::<()>("stop-search", &[]); // as Escape does
    assert!(!entry.get_visible() && entry.text().is_empty());
    expect("after Escape", sessions(), &everything);
    search.emit_clicked();
    entry.set_text("nowhere");
    search.emit_clicked();
    assert!(!entry.get_visible() && entry.text().is_empty());
    expect("after Search again", sessions(), &everything);

    let named_and_checked: Vec<_> = checks.iter().map(|check| (check.label().unwrap(), check.is_active())).collect();
    assert_eq!(named_and_checked.iter().map(|(name, on)| (name.as_str(), *on)).collect::<Vec<_>>(),
               [("Conversations", true), ("Tasks", false), ("Artifacts", false)]);
    assert!(!show_button.has_css_class("on"));
    let [conversations, tasks, artifacts] = &checks[..] else { unreachable!() };
    let menus = || all(list.upcast_ref(), "row-menu").len();
    artifacts.set_active(true);
    assert!(show_button.has_css_class("on"), "not highlighted with a category added");
    assert_eq!((rows().len(), menus()), (everything.len() + 1, everything.len()));
    artifacts.set_active(false);
    assert!(!show_button.has_css_class("on"), "highlighted at the default");
    conversations.set_active(false);
    assert!(show_button.has_css_class("on"), "not highlighted with nothing checked");
    expect("nothing checked", sessions(), &[]);
    assert!(says_none());
    tasks.set_active(true);
    assert!(show_button.has_css_class("on"));
    expect("Tasks", sessions(), &["task-run-2", "task-run-1"]);
    assert_eq!(menus(), 0);
    artifacts.set_active(true);
    tasks.set_active(false);
    expect("Artifacts", sessions(), &[&owned]);
    assert_eq!(menus(), 0);

    conversations.set_active(true);
    tasks.set_active(true);
    show_listing(&w, true);
    assert_eq!(rows().len(), everything.len() + 3);
    let height = bounds(&rows()[0], &w.card).height();
    for row in rows() {
        let row = row.upcast_ref();
        let (time, icons) = (bounds(&find(row, "when").unwrap(), &w.card), all(row, "kind"));
        assert_eq!(icons.is_empty(), find(row, "row-menu").is_some(), "only the user's own have a menu, and only the others an icon");
        for icon in icons {
            let icon = bounds(&icon, &w.card);
            assert!(icon.x() >= time.x() + time.width() - EPSILON, "the icon {} isn't right of the time {}", show(&icon), show(&time));
        }
        assert!((bounds(row, &w.card).height() - height).abs() <= EPSILON, "the rows aren't one height");
    }
    conversations.set_active(false);
    tasks.set_active(false);

    search.emit_clicked();
    entry.set_text("BUDGET");
    expect("Artifacts, searched", sessions(), &[&owned]);
    entry.set_text("merge");
    expect("Artifacts, searched for what's in another category", sessions(), &[]);
    assert!(says_none());
    entry.set_text("");

    w._window.present();
    wait_for(|| show_button.is_mapped() && show_button.width() > 0, "the window");
    show_button.emit_clicked();
    wait_for(|| menu.is_mapped() && checks.iter().all(|check| check.width() > 0), "the Show menu");
    walk(menu.upcast_ref(), menu.upcast_ref(), &mut problems);
    let places: Vec<graphene::Rect> = checks.iter().map(|check| bounds(check, menu.upcast_ref())).collect();
    if places.windows(2).any(|pair| !under(&pair[0], &pair[1]) || pair[0].x() != pair[1].x() || pair[0].width() != pair[1].width()) {
        problems.push(format!("the menu's checkboxes aren't in one column: {}", places.iter().map(show).collect::<Vec<_>>().join("; ")));
    }
    let colours: Vec<gdk::RGBA> = checks.iter().map(|check| check.color()).collect(); // Artifacts' is checked, the rest aren't
    if colours.iter().any(|colour| *colour != colours[0]) {
        problems.push(format!("the menu's checkboxes aren't all one colour: {colours:?}"));
    }
    if colours.contains(&show_button.color()) {
        problems.push("a checkbox is coloured by the highlighted Show button".into());
    }
    menu.popdown();

    artifacts.set_active(false);
    conversations.set_active(true);
    assert!(!show_button.has_css_class("on"));
    report(problems)
}

/// CHAT-9: Deleting removes a conversation immediately and offers Undo; Undo restores it, while
/// dismissing the toast permanently erases it from history.
pub(super) fn delete_conversation_with_undo_and_commit(w: &World) -> Result<(), String> {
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

/// TASK-3, TASK-4: Opening a task shows its details card and run links, the newest first, with clean
/// geometry and hidden composer; clicking a run opens its full conversation with a back link.
pub(super) fn task_view_shows_linked_runs_and_opens_a_run_conversation(shared: &World) -> Result<(), String> {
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
        let newest = labels_in(&runs[0]);
        let oldest = labels_in(&runs[1]);
        if !newest.iter().any(|l| l == "Running") {
            problems.push(format!("the newest run's link, first, is missing Running state: {newest:?}"));
        }
        if !oldest.iter().any(|l| l == "Finished") || !oldest.iter().any(|l| l.contains("Two new roles")) {
            problems.push(format!("the oldest run's link, last, is missing Finished/preview: {oldest:?}"));
        }
    }
    walk(&w.card, &w.card, &mut problems);

    // Clicking the oldest run opens its conversation with reply, back button, and composer.
    if let Some(oldest_run) = runs.into_iter().next_back().and_then(|widget| widget.downcast::<gtk::Button>().ok()) {
        oldest_run.emit_clicked();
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

pub(super) fn labels_in(widget: &gtk::Widget) -> Vec<String> {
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
