use super::*;
use super::conversations::labels_in;

/// Enough to scroll, with something to use in it.
fn board(note: &str) -> serde_json::Value {
    let cards = (0..40).map(|i| json!({"type": "card", "title": format!("Card {i}"), "check": {"done": false}, "body": note}));
    let first = [json!({"type": "text", "text": "Hello $name"}), json!({"type": "input", "id": "name"})];
    json!({"type": "stack", "children": first.into_iter().chain(cards).collect::<Vec<_>>()})
}

fn save(w: &World, slug: &str, title: &str, subtitle: &str, body: serde_json::Value) {
    save_with(w, slug, title, subtitle, body, json!({}));
}

fn save_with(w: &World, slug: &str, title: &str, subtitle: &str, body: serde_json::Value, data: serde_json::Value) {
    w.services.save_artifact(&w.services.draft_artifact(slug, title, subtitle, body, data).unwrap()).unwrap();
    told(w);
}

/// What the desktop does when what Saambha is doing changes.
fn told(w: &World) {
    w.panel.update_status(&w.services.status.activity());
    settle(w);
}

fn lay_out(w: &World) {
    place(w);
    allocate(w);
}

/// Opens the rail's section [name].
fn section(w: &World, name: &str) {
    let buttons = shown_children(&find(&w.card, "rail").unwrap());
    let named = buttons.into_iter().find(|button| button.tooltip_text().is_some_and(|tip| tip.starts_with(name))).unwrap();
    named.downcast::<gtk::Button>().unwrap().emit_clicked();
    settle(w);
}

fn list(w: &World) -> gtk::ListBox {
    all(&w.card, "conversations").into_iter().filter(|list| shown_in(list, &w.card)).find_map(|list| list.downcast().ok()).expect("the sidebar's list")
}

fn titles(w: &World) -> Vec<String> {
    let list = list(w);
    (0..).map_while(|n| list.row_at_index(n)).map(|row| labels_in(row.upcast_ref()).join("/")).collect()
}

fn open(w: &World, at: i32) {
    list(w).row_at_index(at).unwrap().emit_activate();
    settle(w);
}

/// The artifact shown, if one is in place of the conversation.
fn shown(w: &World) -> Option<gtk::Widget> {
    find(&w.card, "artifact-view").filter(|view| shown_in(view, &w.card))
}

fn header(w: &World) -> gtk::Widget {
    find(&w.card, "header").unwrap()
}

fn title(w: &World) -> Option<String> {
    shown(w)?;
    find(&header(w), "title").and_downcast::<gtk::Label>().map(|title| title.label().into())
}

fn check_layout(w: &World, problems: &mut Vec<String>) {
    walk(&w.card, &w.card, problems);
    for check in [each_headers_items_share_its_centre_line, each_headers_items_are_evenly_spaced, the_header_spans_the_card_above_the_sidebar_and_conversation] {
        problems.extend(check(w).err());
    }
}

fn delete(w: &World, at: i32) {
    let row = list(w).row_at_index(at).unwrap();
    find(row.upcast_ref(), "row-menu").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    find(row.upcast_ref(), "danger").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    settle(w);
}

fn artifacts_world() -> World {
    let w = world();
    show_listing(&w, true);
    section(&w, "Artifacts");
    w
}

/// ART-3
pub(super) fn artifacts_are_listed_and_deleted_with_undo(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    assert!(titles(&w).is_empty());
    let says_none = || all(list(&w).upcast_ref(), "empty").iter().any(|label| shown_in(label, &w.card) && labels_in(label) == ["No artifacts"]);
    assert!(says_none(), "before any is saved");
    for (slug, title, subtitle) in [("b", "beta", ""), ("a", "Alpha", "First"), ("c", "Beta", "")] {
        save(&w, slug, title, subtitle, json!({"type": "text", "text": slug}));
    }
    let slugs = || w.services.artifacts.list().into_iter().map(|a| a.slug).collect::<Vec<_>>();
    let count = |n: usize, when: &str| assert_eq!(titles(&w).len(), n, "{when}");
    count(3, "once saved");
    let row = list(&w).row_at_index(0).unwrap();
    assert!(labels_in(row.upcast_ref()).contains(&"First".to_string()));
    let menu = find(row.upcast_ref(), "row-menu").unwrap();
    assert!(!menu.get_visible(), "the menu shows with nothing on its row");

    open(&w, 0);
    assert_eq!(title(&w).as_deref(), Some("Alpha"));
    assert_eq!(list(&w).selected_row(), list(&w).row_at_index(0));
    lay_out(&w);
    let mut problems = Vec::new();
    walk(&w.card, &w.card, &mut problems);

    delete(&w, 0);
    count(2, "once deleted");
    assert!(shown(&w).is_none() && w.panel.toast_visible());
    assert_eq!(labels_in(&find(&w.card, "toast").unwrap())[0], "Deleted Alpha");
    find(&w.card, "toast-action").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    settle(&w);
    count(3, "once undone");
    assert_eq!(title(&w).as_deref(), Some("Alpha"), "it was open");

    // With another open, which the toast shows over; a new toast keeps the first delete.
    delete(&w, 1);
    assert_eq!(title(&w).as_deref(), Some("Alpha"));
    assert!(shown_in(&find(&w.card, "toast").unwrap(), &w.card), "the toast is hidden behind the artifact");
    delete(&w, 1);
    assert_eq!(slugs(), ["a", "c"]);
    count(1, "with a delete to undo");
    // Saved again meanwhile, it's no longer the one deleted.
    save(&w, "c", "Beta", "", json!({"type": "text", "text": "again"}));
    count(2, "once saved again");
    w.panel.quitting();
    settle(&w);
    assert_eq!(slugs(), ["a", "c"]);
    delete(&w, 1);
    w.panel.quitting();
    settle(&w);
    assert_eq!(slugs(), ["a"]);

    // The last one, open.
    open(&w, 0);
    delete(&w, 0);
    count(0, "once the last is deleted");
    assert!(shown(&w).is_none() && says_none(), "the list is blank once the last is deleted");
    find(&w.card, "toast-action").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    settle(&w);
    count(1, "once the last is undone");
    assert!(title(&w).as_deref() == Some("Alpha") && !says_none());

    // Deleted elsewhere, the conversation shows again.
    w.services.delete_artifact("a", None).unwrap();
    told(&w);
    count(0, "once deleted elsewhere");
    assert!(says_none(), "the list is blank once the last is deleted elsewhere");
    assert!(shown(&w).is_none());
    report(problems)
}

/// ART-4, ART-5
pub(super) fn an_open_artifact_changes_in_place(shared: &World) -> Result<(), String> {
    let listed = find(&shared.card, "sidebar").unwrap().get_visible();
    let w = artifacts_world();
    save(&w, "a", "Alpha", "", board("one"));
    open(&w, 0);
    show_listing(&w, listed);
    assert_eq!(title(&w).as_deref(), Some("Alpha"), "putting the sidebar away closed it");
    w._window.present();
    wait_for(|| w._window.is_mapped(), "window to map");
    let view = shown(&w).unwrap();
    let field = first_of::<gtk::Entry>(&view).unwrap();
    field.set_text("Ada");
    assert!(labels_in(&view).contains(&"Hello Ada".to_string()));
    let ticks = || all(&view, "ui-done").into_iter().map(|tick| tick.downcast::<gtk::CheckButton>().unwrap()).collect::<Vec<_>>();
    let tick = ticks()[20].clone();
    tick.set_active(true);
    settle(&w);
    let scroller = tick.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap();
    let adjustment = scroller.vadjustment();
    wait_for(|| adjustment.upper() > adjustment.page_size() && adjustment.page_size() > 0.0, "the artifact to be laid out");
    tick.grab_focus();
    // Scrolling to the focus is animated.
    let still = || {
        let (last, since) = (Cell::new(f64::NAN), Cell::new(Instant::now()));
        wait_for(|| {
            if last.replace(adjustment.value()) != adjustment.value() { since.set(Instant::now()); }
            since.get().elapsed() > Duration::from_millis(300)
        }, "the scrolling to end");
    };
    still();
    let at = adjustment.value();
    assert!(at > 0.0, "it isn't scrolled to its focus");

    save(&w, "a", "Alpha 2", "Newer", board("two"));
    still();

    assert_eq!(title(&w).as_deref(), Some("Alpha 2"));
    let labels = labels_in(&view);
    assert!(!labels.iter().any(|label| label == "Alpha 2"), "the pane repeats the title");
    assert!(["Hello Ada", "Newer", "two"].iter().all(|text| labels.iter().any(|label| label == text)) && !labels.iter().any(|label| label == "one"));
    assert!(tick.has_focus() && ticks()[20] == tick, "the box focused was drawn again");
    assert!(!tick.is_active(), "it was saved unticked");
    assert!((adjustment.value() - at).abs() < f64::from(EPSILON), "it scrolled from {at} to {}", adjustment.value());

    for name in ["Conversations", "Tasks", "Settings"] {
        section(&w, name);
        assert!(shown(&w).is_none(), "{name} left it open");
        section(&w, "Artifacts");
        assert!(shown(&w).is_none(), "it came back after {name}");
        open(&w, 0);
        assert!(shown(&w).is_some());
    }
    // COST-5
    let gone: Vec<_> = { let view = shown(&w).unwrap(); all(&view, "ui-done").iter().chain([&view]).map(|widget| widget.downgrade()).collect() };
    section(&w, "Conversations");
    wait_for(|| gone.iter().all(|widget| widget.upgrade().is_none()), "the artifact closed to be released");
    w._window.set_visible(false);
    Ok(())
}

/// ART-6
pub(super) fn using_an_artifact_leaves_it_as_its_kept(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    let skill = w._dir.path().join("skills/jobs");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: jobs\ndescription: Jobs\nactions:\n  mark: [sh, mark.sh]\n---\n").unwrap();
    std::fs::write(skill.join("mark.sh"), "cat > next; mv next given\n").unwrap();
    let body = json!({"type": "stack", "children": [
        {"type": "card", "title": "One", "check": {"done": false, "action": "jobs.mark"}},
        {"type": "check", "text": "Two", "done": true},
        {"type": "choices", "text": "Which?", "options": ["Google", "Meta"]}]});
    save(&w, "a", "Alpha", "", body.clone());
    let kept = w.services.artifacts.get("a").unwrap();
    open(&w, 0);
    let ticks = || all(&shown(&w).unwrap(), "ui-done").into_iter().map(|tick| tick.downcast::<gtk::CheckButton>().unwrap()).collect::<Vec<_>>();
    let ticked = || ticks().iter().map(|tick| tick.is_active()).collect::<Vec<_>>();
    let submit = || find(&find(&shown(&w).unwrap(), "ui-choices").unwrap(), "primary").and_downcast::<gtk::Button>().unwrap();

    ticks()[0].set_active(true);
    ticks()[1].set_active(false);
    let given = skill.join("given");
    wait_for(|| given.exists(), "the card's action to run");
    let given: serde_json::Value = serde_json::from_slice(&std::fs::read(&given).unwrap()).unwrap();
    assert_eq!((&given["source"]["title"], &given["source"]["check"]["done"]), (&json!("One"), &json!(true)));
    told(&w);
    assert_eq!(ticked(), [true, false], "showing it again undid the ticks");

    first_of::<gtk::CheckButton>(&find(&shown(&w).unwrap(), "ui-choices").unwrap()).unwrap().set_active(true);
    submit().emit_clicked();
    let chat = w.services.chats_of_artifact("a").selected;
    let sent = || w.services.history.page(&chat, None, 1).entries.iter().any(|entry| entry.said == "Google");
    wait_for(sent, "the answer in the artifact's conversation");
    told(&w);
    assert!(title(&w).as_deref() == Some("Alpha") && !submit().get_visible(), "the answer took the artifact off");
    assert_eq!(ticked(), [true, false]);
    assert_eq!(w.services.artifacts.get("a").unwrap(), kept);

    save(&w, "a", "Alpha", "", body);
    assert_eq!(ticked(), [false, true], "it was saved as it was");
    ticks()[0].set_active(true);
    section(&w, "Conversations");
    section(&w, "Artifacts");
    open(&w, 0);
    assert_eq!(ticked(), [false, true], "it opened as it was used");
    Ok(())
}

/// ART-14, ART-15, ART-16, CHAT-17
pub(super) fn an_artifact_has_its_own_chats_beside_it(shared: &World) -> Result<(), String> {
    let listed = find(&shared.card, "sidebar").unwrap().get_visible();
    let w = artifacts_world();
    let wide = json!({"type": "stack", "children": [{"type": "text", "text": "words ".repeat(200)}, {"type": "table", "columns": ["Role", "Where"], "rows": [["SWE", "Warsaw"]]},
        {"type": "check", "text": "Tick", "done": false}]});
    save(&w, "a", "Alpha", "First", wide.clone());
    save(&w, "a", "Alpha", "First, again", wide);
    save(&w, "b", "Beta", "", json!({"type": "text", "text": "b"}));
    let input = first_of::<gtk::TextView>(&main_widget(&w)).unwrap().buffer();
    let typed = || input.text(&input.start_iter(), &input.end_iter(), false).to_string();
    let said = || all(&w.card, "said").into_iter().filter(|said| shown_in(said, &w.card)).flat_map(|said| labels_in(&said)).collect::<Vec<_>>();
    let named = || find(&header(&w), "title").and_downcast::<gtk::Label>().unwrap().label();
    let toggle = || button(&header(&w), "Chat").and_downcast::<gtk::ToggleButton>().unwrap();
    let switcher = || all(&w.card, "bar").into_iter().filter(|bar| shown_in(bar, &w.card))
        .find(|bar| button(bar, "New chat").is_some()).map(|bar| first_of::<gtk::DropDown>(&bar).unwrap());
    let chats = || {
        let listed = switcher().unwrap().model().unwrap();
        (0..listed.n_items()).map(|at| listed.item(at).and_downcast::<gtk::StringObject>().unwrap().string().to_string()).collect::<Vec<_>>()
    };
    let click = |tooltip: &str| {
        button(&w.card, tooltip).and_downcast::<gtk::Button>().unwrap().emit_clicked();
        settle(&w);
    };
    let selected = |slug: &str| w.services.chats_of_artifact(slug).selected;
    let footer = find(&w.card, "footer").unwrap();
    let elsewhere = said();
    assert!(!elsewhere.is_empty());
    input.set_text("for the conversation");
    assert!(!toggle().get_visible() && switcher().is_none(), "the chat's controls show with no artifact open");

    open(&w, 0);
    assert!(toggle().get_visible() && toggle().is_active() && shown_in(&footer, &w.card) && said().is_empty());
    assert_eq!((typed().as_str(), named().as_str()), ("", "Alpha"));
    let chat = selected("a");
    assert_eq!(chats(), ["New conversation"]);
    click("New chat");
    assert_eq!((chats(), selected("a")), (vec!["New conversation".to_string()], chat.clone()), "an empty one was left for another");
    show_listing(&w, listed);
    let mut problems = Vec::new();
    check_layout(&w, &mut problems);
    let (artifact, beside) = (bounds(&shown(&w).unwrap(), &w.card), bounds(&find(&w.card, "beside").unwrap(), &w.card));
    // The card's border comes off the artifact's side, as it does off the conversation's alone.
    for (what, side, width) in [("the artifact", artifact, theme::CONVERSATION_WIDTH - 2 * theme::HAIRLINE), ("its chat", beside, theme::CONVERSATION_WIDTH)] {
        if (side.width() - width as f32).abs() > EPSILON {
            problems.push(format!("{what} is {} wide, not {width}", side.width()));
        }
    }
    if w.placed.get() != w.laid_out.get() {
        problems.push(format!("placed as {:?}, but laid out {:?}", w.placed.get(), w.laid_out.get()));
    }

    input.set_text("add a row");
    click("Send");
    // It's kept before the status says its command runs, which is what has the panel read it.
    wait_for(|| { told(&w); said() == ["add a row"] && chats() == ["add a row"] }, "the message in the artifact's chat, titled with it");
    assert!(w.services.history.has(&chat), "it's in another conversation");
    assert_eq!(w.services.open.shown().as_deref(), Some("current"));
    input.set_text("for a");
    show_listing(&w, true);
    open(&w, 1);
    assert!(said().is_empty() && typed().is_empty(), "another's chat shows {:?}, and {:?} typed", said(), typed());

    let width = w.placed.get().0;
    toggle().emit_clicked();
    settle(&w);
    show_listing(&w, true);
    assert!(!shown_in(&footer, &w.card) && w.placed.get().0 == width - theme::CONVERSATION_WIDTH);
    check_layout(&w, &mut problems);
    open(&w, 0);
    assert!(!shown_in(&footer, &w.card) && !toggle().is_active());
    let kept = std::fs::read_dir(w._dir.path()).unwrap().flatten().find(|file| file.file_name() == "artifact_chat.json").expect("whether it's open is kept");
    assert_eq!(std::fs::read_to_string(kept.path()).unwrap(), "false");
    section(&w, "Conversations");
    assert!(shown_in(&footer, &w.card), "the conversation's gone with the artifact's");
    assert_eq!((said(), typed().as_str()), (elsewhere, "for the conversation"));
    assert!(find(&w.card, "beside").is_none());
    assert_eq!(named(), "play some music");
    assert!(!toggle().get_visible() && !first_of::<gtk::DropDown>(&header(&w)).unwrap().get_visible(), "the artifact's controls stay once it's closed");

    section(&w, "Artifacts");
    open(&w, 0);
    toggle().emit_clicked();
    assert!(shown_in(&footer, &w.card));
    assert_eq!((said(), typed().as_str()), (vec!["add a row".to_string()], "for a"));

    let tick = find(&shown(&w).unwrap(), "ui-done").and_downcast::<gtk::CheckButton>().unwrap();
    tick.set_active(true);
    click("New chat");
    let second = selected("a");
    assert!(second != chat && said().is_empty() && typed().is_empty());
    assert_eq!((chats(), switcher().unwrap().selected()), (vec!["New conversation".to_string(), "add a row".into()], 0));

    switcher().unwrap().set_selected(1);
    settle(&w);
    assert_eq!((selected("a"), typed().as_str(), said()), (chat, "for a", vec!["add a row".to_string()]));
    assert!(tick.is_active() && tick.is_ancestor(&w.card), "switching chats drew the artifact again");
    switcher().unwrap().set_selected(0);
    settle(&w);

    open(&w, 1);
    assert_eq!(chats(), ["New conversation"]);
    open(&w, 0);
    assert!(selected("a") == second && said().is_empty());
    report(problems)
}

/// ART-14, ART-17, CHAT-8
pub(super) fn a_conversation_is_opened_in_an_artifact_from_its_rows_menu(_: &World) -> Result<(), String> {
    let w = world();
    show_listing(&w, true);
    let rows = || (0..).map_while(|at| list(&w).row_at_index(at)).filter(|row| row.is_activatable()).collect::<Vec<_>>();
    let open_menu = |row: &gtk::ListBoxRow| {
        let button = find(row.upcast_ref(), "row-menu").and_downcast::<gtk::Button>().unwrap();
        button.emit_clicked();
        first_of::<gtk::Popover>(button.upcast_ref()).unwrap()
    };
    let items = |menu: &gtk::Popover| all(menu.upcast_ref(), "item").into_iter().filter(|item| shown_in(item, &menu.child().unwrap()))
        .map(|item| labels_in(&item)[0].clone()).collect::<Vec<_>>();
    let click = |menu: &gtk::Popover, label: &str| {
        let item = all(menu.upcast_ref(), "item").into_iter().find(|item| labels_in(item)[0] == label).unwrap_or_else(|| panic!("no {label} in the menu"));
        item.downcast::<gtk::Button>().unwrap().emit_clicked();
        settle(&w);
    };
    let pinned = || std::fs::read_to_string(w._dir.path().join("pinned.json")).unwrap();
    let title_of = |slug: &str| w.services.artifacts.get(slug).unwrap().title;
    let chat_toggle = || button(&header(&w), "Chat").and_downcast::<gtk::ToggleButton>().unwrap();
    let said = || all(&w.card, "said").into_iter().filter(|said| shown_in(said, &w.card)).flat_map(|said| labels_in(&said)).collect::<Vec<_>>();

    w.panel.toggle_pin("earlier");
    told(&w); // so that nothing but the artifacts changes as they're saved
    let row = rows()[0].clone();
    let menu = open_menu(&row);
    assert_eq!(items(&menu), ["Unpin", "Branch", "Delete"], "with no artifacts");
    menu.popdown();
    let long = "Zones, with a name long enough that it's cut short in a menu as wide as the sidebar";
    for (slug, title) in [("z", long), ("b", "beta"), ("a", "Alpha")] {
        save(&w, slug, title, "", json!({"type": "text", "text": slug}));
    }

    w._window.present();
    wait_for(|| w._window.is_mapped() && row.width() > 0, "the window");
    let menu = open_menu(&row);
    assert_eq!(items(&menu), ["Unpin", "Branch", "Open in artifact", "Delete"], "the same row's menu, once some are saved");
    let submenu_of = |menu: &gtk::Popover| {
        let trigger = all(menu.upcast_ref(), "item").into_iter().find(|item| labels_in(item)[0] == "Open in artifact").unwrap();
        first_of::<gtk::Popover>(&trigger).unwrap()
    };
    let submenu = submenu_of(&menu);
    assert!(!submenu.is_visible());
    click(&menu, "Open in artifact");
    assert!(submenu.is_visible());
    assert_eq!(items(&submenu), ["Alpha", "beta", long]);
    wait_for(|| submenu.is_mapped() && all(submenu.upcast_ref(), "item").iter().all(|item| item.width() > 0), "the artifacts in the submenu");
    let mut problems = Vec::new();
    walk(submenu.upcast_ref(), submenu.upcast_ref(), &mut problems);
    click(&menu, "Open in artifact");
    assert!(!submenu.is_visible());
    walk(menu.upcast_ref(), menu.upcast_ref(), &mut problems);
    menu.popdown();
    w._window.set_visible(false);

    // One deleted isn't offered, even while that can be undone; nor is one deleted since it was listed gone to.
    section(&w, "Artifacts");
    open(&w, 0);
    chat_toggle().set_active(false);
    delete(&w, 2);
    section(&w, "Conversations");
    let before = rows().len();
    let menu = open_menu(&rows()[0]);
    let submenu = submenu_of(&menu);
    click(&menu, "Open in artifact");
    assert_eq!(items(&submenu), ["Alpha", "beta"]);
    w.services.delete_artifact("a", None).unwrap();
    click(&submenu, "Alpha");
    assert!(shown(&w).is_none() && rows().len() == before && pinned().contains("earlier"));

    let menu = open_menu(&rows()[0]);
    let submenu = submenu_of(&menu);
    click(&submenu, "beta");
    assert_eq!((title(&w), said()), (Some(title_of("b")), vec!["what's the difference between git merge and git rebase".to_string()]));
    assert!(chat_toggle().is_active() && find(&w.card, "beside").is_some(), "its chat is hidden");
    assert_eq!(list(&w).selected_row(), list(&w).row_at_index(0), "the artifact isn't selected in Artifacts");
    let chats = w.services.chats_of_artifact("b");
    assert_eq!((chats.selected.as_str(), chats.owned.len()), ("earlier", 2));
    assert!(!pinned().contains("earlier"));
    lay_out(&w);
    check_layout(&w, &mut problems);

    section(&w, "Conversations");
    assert_eq!(rows().len(), before - 1, "it's still in Conversations");
    assert!(all(list(&w).upcast_ref(), "section-label").is_empty(), "it's still pinned");
    assert_eq!(w.services.open.shown().as_deref(), Some("current"));

    // The one open leaves New conversation open in its place.
    let menu = open_menu(&list(&w).selected_row().unwrap());
    let submenu = submenu_of(&menu);
    click(&submenu, "beta");
    assert_eq!(w.services.chats_of_artifact("b").selected, "current");
    section(&w, "Conversations");
    assert!(said().is_empty() && w.services.open.shown().is_none());

    section(&w, "Artifacts");
    delete(&w, 0);
    find(&w.card, "toast-action").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    settle(&w);
    open(&w, 0);
    assert!(!said().is_empty(), "undoing the delete lost its conversation");
    delete(&w, 0);
    w.panel.quitting();
    settle(&w);
    assert!(!w.services.history.has("earlier") && !w.services.history.has("current"));
    report(problems)
}

/// A skill whose "list" says what it's given in runs, then prints jobs.json, and whose "mark" copies next.json there;
/// while there's a file "broken", both fail.
fn jobs_skill(w: &World, jobs: serde_json::Value) -> std::path::PathBuf {
    let skill = w._dir.path().join("skills/jobs");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: jobs\ndescription: Jobs\nactions:\n  mark: [sh, mark.sh]\ndata:\n  list: [sh, list.sh]\n---\n").unwrap();
    std::fs::write(skill.join("list.sh"), "echo \"$(cat)\" >> runs\nif [ -e broken ]; then echo No network >&2; exit 1; fi\ncat jobs.json\n").unwrap();
    std::fs::write(skill.join("mark.sh"), "cat > given\nif [ -e broken ]; then echo No network >&2; exit 1; fi\ncp next.json jobs.json\n").unwrap();
    std::fs::write(skill.join("jobs.json"), jobs.to_string()).unwrap();
    skill
}

fn runs(skill: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(skill.join("runs")).unwrap_or_default().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn says(w: &World, text: &str) -> bool {
    shown(w).is_some_and(|view| labels_in(&view).iter().any(|label| label.contains(text)))
}

fn dimmed(w: &World) -> bool {
    !all(&shown(w).unwrap(), "ui-reloading").is_empty()
}

/// ART-8, ART-9, COMP-10, COMP-11, COMP-13
pub(super) fn an_artifact_shows_its_data_as_it_comes(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    let jobs = |titles: &[&str]| titles.iter().map(|title| json!({"title": title, "done": false})).collect::<serde_json::Value>();
    let skill = jobs_skill(&w, jobs(&["Engineer", "Trader"]));
    let body = json!({"type": "stack", "children": [
        {"type": "stack", "direction": "horizontal", "children": [{"type": "input", "id": "q", "placeholder": "Search"},
            {"type": "select", "id": "board", "options": ["Open", "Closed with a name long enough that it's cut short when the sidebar takes its room"]}]},
        {"type": "text", "text": "$board of $of: $found.count"},
        {"type": "grid", "id": "found", "each": "jobs", "search": "$q", "template": {"type": "card", "title": "$item.title", "body": "in $board"}, "empty": {"type": "text", "text": "None found"}},
        {"type": "text", "text": "beside"}]});
    let data = json!({"of": {"value": "$board"}, "jobs": {"source": "jobs.list", "with": {"board": "$board"}}, "typed": {"source": "jobs.list", "with": {"typed": "$q"}}});
    save_with(&w, "a", "Alpha", "", body.clone(), data.clone());
    list(&w).row_at_index(0).unwrap().emit_activate();
    wait_for(|| shown(&w).is_some(), "the artifact to open");
    assert!(says(&w, "beside") && !all(&shown(&w).unwrap(), "ui-skeleton").is_empty(), "it isn't shown as loading");
    wait_for(|| says(&w, "Engineer") && says(&w, "Trader") && !dimmed(&w), "its data");
    wait_for(|| runs(&skill).len() == 2, "both sources to run");
    assert!(says(&w, "Open of $board: 2") && all(&shown(&w).unwrap(), "ui-skeleton").is_empty());
    lay_out(&w);
    let mut problems = Vec::new();
    walk(&w.card, &w.card, &mut problems);

    // Typing searches at once, and runs what's run with it once it rests.
    w._window.present();
    wait_for(|| w._window.is_mapped(), "window to map");
    let field = first_of::<gtk::Entry>(&shown(&w).unwrap()).unwrap();
    field.grab_focus();
    for typed in ["e", "en", "eng"] {
        field.set_text(typed);
        field.set_position(-1);
    }
    assert!(says(&w, "Engineer") && !says(&w, "Trader") && says(&w, "Open of $board: 1"));
    field.set_text("nobody");
    field.set_position(3);
    assert!(says(&w, "None found") && runs(&skill).len() == 2);
    wait_for(|| runs(&skill).len() == 3, "the source run with what's typed");
    assert_eq!(runs(&skill)[2], json!({"typed": "nobody"}));
    field.set_text("");
    wait_for(|| runs(&skill).len() == 4, "it to run again");
    let select = find(&shown(&w).unwrap(), "ui-select").and_downcast::<gtk::DropDown>().unwrap();
    std::fs::write(skill.join("jobs.json"), jobs(&["Trader", "Quant"]).to_string()).unwrap();
    select.set_selected(1);
    assert!(says(&w, "Closed") && dimmed(&w) && says(&w, "Engineer"), "what it last gave went, or isn't dimmed");
    wait_for(|| says(&w, "Quant") && !dimmed(&w), "the other board's jobs");
    assert!(!says(&w, "Engineer") && runs(&skill).len() == 5);

    // What fails leaves what there was, till a refresh gets it.
    field.set_text("qua");
    field.set_position(2);
    std::fs::write(skill.join("broken"), "").unwrap();
    assert!(w.services.refresh_artifact("a"));
    told(&w);
    wait_for(|| says(&w, "load jobs: No network") && !dimmed(&w), "the error");
    assert!(says(&w, "Quant"));
    lay_out(&w);
    walk(&w.card, &w.card, &mut problems);
    std::fs::remove_file(skill.join("broken")).unwrap();
    std::fs::write(skill.join("jobs.json"), "not JSON").unwrap();
    w.services.refresh_artifact("a");
    told(&w);
    wait_for(|| says(&w, "what it printed"), "what it printed to be refused");
    std::fs::write(skill.join("jobs.json"), jobs(&["Quant 2"]).to_string()).unwrap();
    w.services.refresh_artifact("a");
    told(&w);
    wait_for(|| says(&w, "Quant 2") && !says(&w, "load jobs"), "its data again");
    assert_eq!((field.text().as_str(), field.position(), select.selected()), ("qua", 2, 1));
    assert!(field.has_focus() || field.focus_child().is_some(), "the focus went");

    // Saved again, only what's new runs, and what's typed and picked stays.
    wait_for(|| !dimmed(&w), "the runs to end");
    linger();
    let before = runs(&skill).len();
    let more = json!({"of": {"value": "more"}, "jobs": data["jobs"], "typed": data["typed"], "new": {"source": "jobs.list", "with": {"new": 1}}});
    save_with(&w, "a", "Alpha", "", body, more);
    wait_for(|| runs(&skill).len() > before, "the new source to run");
    linger();
    assert_eq!(runs(&skill)[before..], [json!({"new": 1})]);
    assert!(says(&w, "of more: 1") && field.text() == "qua" && select.selected() == 1);

    // The chat opened again gets its data once, though a refresh came while it was closed.
    let before = runs(&skill).len();
    std::fs::write(skill.join("jobs.json"), jobs(&["Quant 3"]).to_string()).unwrap();
    w.services.refresh_artifact("a");
    w.panel.reopened();
    assert!(says(&w, "Quant 2") && dimmed(&w), "what it last gave went, or isn't dimmed");
    told(&w);
    wait_for(|| says(&w, "Quant 3") && !dimmed(&w), "its data as the chat opens");
    linger();
    assert_eq!(runs(&skill).len(), before + 3);
    assert!(field.text() == "qua" && select.selected() == 1);
    w._window.set_visible(false);
    report(problems)
}

/// ART-7, ART-11, ART-12, ART-13
pub(super) fn a_stream_runs_while_its_artifact_shows(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    let skill = w._dir.path().join("skills/jobs");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: jobs\ndescription: Jobs\nactions:\n  mark: [sh, mark.sh]\ndata:\n  watch: {run: [sh, watch.sh], stream: true}\n---\n").unwrap();
    // Says what it's given and what process it is, then goes on printing what comes to be in lines, unless it's to finish.
    // Without inotify, as in some containers, tail looks only once a second unless told otherwise.
    std::fs::write(skill.join("watch.sh"), "echo \"$(cat)\" >> runs\nif [ -e finish ]; then cat lines; exit; fi\ntail -n +1 -s 0.01 -f lines &\necho $! >> processes\nwait\n").unwrap();
    std::fs::write(skill.join("mark.sh"), "touch marked\n").unwrap();
    std::fs::write(skill.join("lines"), "").unwrap();
    let print = |lines: &str| std::io::Write::write_all(&mut std::fs::File::options().append(true).open(skill.join("lines")).unwrap(), lines.as_bytes()).unwrap();
    let process = |run: usize| std::fs::read_to_string(skill.join("processes")).unwrap_or_default().lines().nth(run).map(String::from);
    let going = |run: usize| process(run).is_some_and(|process| Path::new("/proc").join(process).join("fd").read_dir().is_ok_and(|mut open| open.next().is_some()));
    let body = json!({"type": "stack", "children": [{"type": "input", "id": "q"}, {"type": "button", "label": "Mark", "action": "jobs.mark"}, {"type": "text", "text": "now $live.n"}]});
    let data = json!({"live": {"source": "jobs.watch", "with": {"of": "$q"}}});
    save_with(&w, "a", "Alpha", "", body.clone(), data.clone());
    save(&w, "b", "Beta", "", json!({"type": "text", "text": "other"}));
    open(&w, 0);
    wait_for(|| going(0), "the stream to start");
    assert!(!all(&shown(&w).unwrap(), "ui-skeleton").is_empty(), "it isn't shown as loading");
    print("{\"n\": 1}\n\n");
    wait_for(|| says(&w, "now 1"), "its first data");
    assert!(!dimmed(&w));
    print("oops\n");
    wait_for(|| says(&w, "load live: what it printed"), "the error");
    assert!(says(&w, "now 1") && !dimmed(&w));

    // However fast they come, few show, the last among them.
    let label = all(&shown(&w).unwrap(), "ui-text").into_iter().find_map(|text| text.downcast::<gtk::Label>().ok()).unwrap();
    let (changes, since) = (Rc::new(Cell::new(0)), Instant::now());
    let counting = label.connect_label_notify(glib::clone!(#[strong] changes, move |_| changes.set(changes.get() + 1)));
    for n in 2..=60 {
        print(&format!("{{\"n\": {n}}}\n"));
        let until = Instant::now() + Duration::from_millis(10);
        wait_for(|| Instant::now() >= until, "a moment");
    }
    wait_for(|| says(&w, "now 60"), "the last");
    label.disconnect(counting);
    assert!(!says(&w, "load live") && (2..=since.elapsed().as_millis() / 100 + 1).contains(&changes.get()), "{} changes in {:?}", changes.get(), since.elapsed());

    // An action, a refresh and a save leave it running.
    find(&shown(&w).unwrap(), "ui-button").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    wait_for(|| skill.join("marked").exists(), "the action to run");
    w.services.refresh_artifact("a");
    told(&w);
    save_with(&w, "a", "Alpha 2", "", body, data);
    linger();
    assert!(runs(&skill).len() == 1 && going(0) && !dimmed(&w));

    // Another value starts it again, once that rests.
    let field = first_of::<gtk::Entry>(&shown(&w).unwrap()).unwrap();
    std::fs::write(skill.join("lines"), "").unwrap();
    field.set_text("x");
    field.set_text("xy");
    assert!(going(0) && !dimmed(&w));
    wait_for(|| going(1), "it to start again");
    assert!(dimmed(&w) && says(&w, "now 60"), "what it last gave went, or isn't dimmed");
    wait_for(|| !going(0), "the first to stop");
    assert_eq!(runs(&skill), [json!({"of": ""}), json!({"of": "xy"})]);
    print("{\"n\": 61}\n");
    wait_for(|| says(&w, "now 61") && !dimmed(&w), "its data");

    // It runs only while the chat's open, whatever is still to come.
    field.set_text("z");
    w.panel.closed();
    wait_for(|| !going(1), "it to stop as the chat closes");
    linger();
    told(&w);
    assert_eq!(runs(&skill).len(), 2, "it started with the chat closed");
    w.panel.reopened();
    assert!(says(&w, "now 61") && dimmed(&w), "it's of another value");
    wait_for(|| going(2) && says(&w, "now 61") && !dimmed(&w), "it to start as the chat opens");

    // Another artifact, or the conversation, in its place stops it.
    open(&w, 1);
    wait_for(|| !going(2), "it to stop as another opens");
    open(&w, 0);
    wait_for(|| going(3), "it to start as it opens");
    section(&w, "Conversations");
    wait_for(|| !going(3), "it to stop as the conversation shows");

    // Finished, it starts again on a refresh, and by nothing else.
    std::fs::write(skill.join("finish"), "").unwrap();
    section(&w, "Artifacts");
    open(&w, 0);
    wait_for(|| says(&w, "now 61"), "all it gives");
    linger();
    find(&shown(&w).unwrap(), "ui-button").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    linger();
    assert_eq!(runs(&skill).len(), 5);
    print("{\"n\": 62}\n");
    w.services.refresh_artifact("a");
    told(&w);
    assert!(!dimmed(&w));
    wait_for(|| says(&w, "now 62"), "it to run again");
    assert!(!says(&w, "load live") && runs(&skill).len() == 6);
    Ok(())
}

/// COMP-15, COMP-18
pub(super) fn a_table_and_a_chart_change_in_place(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    let body = json!({"type": "stack", "children": [{"type": "table", "columns": "$t.columns", "rows": "$t.rows"},
        {"type": "chart", "title": "Load", "labels": "$c.labels", "series": [{"name": "CPU", "values": "$c.cpu"}]}]});
    let show = |columns: &[&str], rows: serde_json::Value, cpu: &[u32]| save_with(&w, "a", "Alpha", "", body.clone(),
        json!({"t": {"value": {"columns": columns, "rows": rows}}, "c": {"value": {"labels": cpu, "cpu": cpu}}}));
    show(&["Host", "Load"], json!([["a", "1"], ["b", "2"], ["c", "3"]]), &[1, 2]);
    open(&w, 0);
    let view = shown(&w).unwrap();
    let cells = || all(&view, "ui-cell").into_iter().map(|cell| cell.downcast::<gtk::Label>().unwrap()).collect::<Vec<_>>();
    let texts = || cells().iter().map(|cell| cell.text().to_string()).collect::<Vec<_>>();
    let (was, plot) = (cells(), find(&view, "ui-chart").unwrap());
    was[5].select_region(0, 1);

    show(&["Host", "Load"], json!([["c", "3"], ["d", "4"], ["a", "5"]]), &[1, 2, 3]);

    assert_eq!(texts(), ["c", "3", "d", "4", "a", "5"]);
    let now = cells();
    assert!((&now[0], &now[1], &now[4], &now[5]) == (&was[4], &was[5], &was[0], &was[1]), "the rows that stay were drawn again");
    assert_eq!(now[1].selection_bounds(), Some((0, 1)), "what was selected isn't");
    assert!(was[2].parent().is_none() && find(&view, "ui-chart").unwrap() == plot);
    lay_out(&w);
    let mut problems = Vec::new();
    walk(&w.card, &w.card, &mut problems);
    let tops: Vec<_> = now.iter().step_by(2).map(|cell| bounds(cell, &w.card).y()).collect();
    let last: Vec<_> = now.iter().map(|cell| cell.has_css_class("last-row")).collect();
    if !tops.is_sorted() || last != [false, false, false, false, true, true] {
        problems.push(format!("the rows are at {tops:?}, the last ones {last:?}"));
    }

    now[1].select_region(0, 0); // GTK's Broadway backend crashes as a label with a selection goes
    show(&["Host", "Heat"], json!([["c", "3"]]), &[]);
    assert!(texts() == ["c", "3"] && cells()[0] != now[0], "other columns are another table");
    report(problems)
}

/// COMP-17
pub(super) fn a_chart_fits_its_place(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    let long = "a name long enough that a legend with a few of them has to wrap";
    let labels: Vec<_> = (0..500).map(|i| format!("label {i}")).collect();
    let values: Vec<_> = (0..500).map(|i| (i % 7 != 0).then(|| f64::from(i) * 1e6)).collect();
    let chart = |rest: serde_json::Value| {
        let mut chart = json!({"type": "chart", "title": long, "unit": " requests a second", "labels": labels,
            "series": [{"name": long, "values": values}, {"name": "B", "values": values}, {"name": "C", "values": vec![(); 500]}]});
        chart.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        chart
    };
    let empty = json!({"title": "", "labels": [], "series": [{"name": "A", "values": []}]});
    let one = json!({"title": "", "labels": [long], "series": [{"name": "A", "values": [-1]}]});
    save(&w, "a", "Alpha", "", json!({"type": "stack", "children": [chart(json!({})), {"type": "grid", "columns": 4, "children":
        [chart(json!({"kind": "bar"})), chart(empty.clone()), chart(one), {"type": "card", "title": "In a card", "children": [chart(json!({}))]}]}, chart(empty)]}));
    open(&w, 0);
    lay_out(&w);
    let mut problems = Vec::new();
    walk(&w.card, &w.card, &mut problems);
    let plots = all(&shown(&w).unwrap(), "ui-chart");
    for plot in &plots {
        let (its, within) = (bounds(plot, &w.card), bounds(&plot.parent().unwrap(), &w.card));
        if (its.width() - within.width()).abs() > EPSILON || (its.height() - bounds(&plots[0], &w.card).height()).abs() > EPSILON {
            problems.push(format!("a chart is {} in {}", super::show(&its), super::show(&within)));
        }
    }
    // Drawn, whatever its room.
    w._window.present();
    wait_for(|| w._window.is_mapped(), "window to map");
    for plot in &plots {
        let controllers = plot.observe_controllers();
        let pointer = (0..controllers.n_items()).find_map(|i| controllers.item(i).and_downcast::<gtk::EventControllerMotion>()).unwrap();
        pointer.emit_by_name::<()>("motion", &[&f64::from(plot.width() / 2), &0.0]);
        lay_out(&w);
        let snapshot = gtk::Snapshot::new();
        plot.parent().unwrap().snapshot_child(plot, &snapshot);
        if snapshot.to_node().is_none() {
            problems.push("a chart draws nothing".into());
        }
    }
    w._window.set_visible(false);
    report(problems)
}

/// ART-10
pub(super) fn a_tick_stays_only_if_its_action_succeeds(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    let jobs = |done: bool| json!([{"title": "Engineer", "done": done}, {"title": "Trader", "done": false}]);
    let skill = jobs_skill(&w, jobs(false));
    std::fs::write(skill.join("next.json"), jobs(true).to_string()).unwrap();
    let body = json!({"type": "stack", "each": "jobs", "template": {"type": "card", "title": "$item.title", "check": {"done": "$item.done", "action": "jobs.mark"}}});
    save_with(&w, "a", "Alpha", "", body, json!({"jobs": {"source": "jobs.list"}}));
    open(&w, 0);
    wait_for(|| says(&w, "Trader"), "its data");
    let tick = |i: usize| all(&shown(&w).unwrap(), "ui-done")[i].clone().downcast::<gtk::CheckButton>().unwrap();

    std::fs::write(skill.join("broken"), "").unwrap();
    tick(0).set_active(true);
    assert!(tick(0).is_active(), "it doesn't show at once");
    wait_for(|| !tick(0).is_active(), "the tick to be undone");
    assert!(says(&w, "work: No network") && runs(&skill).len() == 1);
    lay_out(&w);
    let mut problems = Vec::new();
    walk(&w.card, &w.card, &mut problems);

    std::fs::remove_file(skill.join("broken")).unwrap();
    tick(0).set_active(true);
    assert!(!says(&w, "work: "));
    wait_for(|| {
        assert!(tick(0).is_active(), "it came undone before its data came");
        runs(&skill).len() == 2 && !dimmed(&w)
    }, "its data again");
    let given: serde_json::Value = serde_json::from_slice(&std::fs::read(skill.join("given")).unwrap()).unwrap();
    assert_eq!(given["source"], json!({"type": "card", "title": "Engineer", "check": {"done": true, "action": "jobs.mark"}}));
    // Its data doesn't say so.
    tick(1).set_active(true);
    wait_for(|| !tick(1).is_active(), "what its data says");
    assert!(tick(0).is_active() && !says(&w, "work: "));
    report(problems)
}

/// ART-4, ART-5
pub(super) fn an_older_version_is_only_read_till_restored(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    save(&w, "a", "First", "", json!({"type": "check", "text": "one", "done": false}));
    open(&w, 0);
    let view = shown(&w).unwrap();
    let versions = first_of::<gtk::DropDown>(&header(&w)).unwrap();
    let restore = find(&header(&w), "primary").and_downcast::<gtk::Button>().unwrap();
    let names = || {
        let model = versions.model().and_downcast::<gtk::StringList>().unwrap();
        (0..).map_while(|n| model.string(n)).map(String::from).collect::<Vec<_>>()
    };
    assert!(!versions.get_visible() && !restore.get_visible());
    save(&w, "a", "Second", "", json!({"type": "check", "text": "two", "done": false}));
    assert!(versions.get_visible() && !restore.get_visible());
    assert_eq!((names(), versions.selected()), (vec!["v2".into(), "v1".into()], 0));
    let tick = || all(&view, "ui-done").remove(0);

    versions.set_selected(1);
    settle(&w);
    assert_eq!(title(&w).as_deref(), Some("First"));
    assert!(restore.get_visible() && !tick().is_sensitive());
    lay_out(&w);
    let mut problems = Vec::new();
    check_layout(&w, &mut problems);

    save(&w, "a", "Third", "", json!({"type": "check", "text": "three", "done": false}));
    assert_eq!(title(&w).as_deref(), Some("First"), "a save took it off the version picked");
    assert_eq!((names(), versions.selected()), (vec!["v3".into(), "v2".into(), "v1".into()], 2));

    restore.emit_clicked();
    told(&w);
    assert_eq!(title(&w).as_deref(), Some("First"));
    assert_eq!((names().len(), versions.selected(), restore.get_visible(), tick().is_sensitive()), (4, 0, false, true));
    assert_eq!(w.services.artifacts.get("a").unwrap().version, 4);
    report(problems)
}
