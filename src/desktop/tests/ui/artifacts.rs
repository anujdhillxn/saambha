use super::*;
use super::conversations::labels_in;

/// Enough to scroll, with something to use in it.
fn board(note: &str) -> serde_json::Value {
    let cards = (0..40).map(|i| json!({"type": "card", "title": format!("Card {i}"), "check": {"done": false}, "body": note}));
    let first = [json!({"type": "text", "text": "Hello $name"}), json!({"type": "input", "id": "name"})];
    json!({"type": "stack", "children": first.into_iter().chain(cards).collect::<Vec<_>>()})
}

fn save(w: &World, slug: &str, title: &str, subtitle: &str, body: serde_json::Value) {
    w.services.save_artifact(&w.services.draft_artifact(slug, title, subtitle, body).unwrap()).unwrap();
    told(w);
}

/// What the desktop does when what Saambha is doing changes.
fn told(w: &World) {
    w.panel.update_status(&w.services.status.activity());
    settle(w);
}

fn lay_out(w: &World) {
    let (width, height) = w.laid_out.get();
    w.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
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

fn title(w: &World) -> Option<String> {
    find(&shown(w)?, "artifact-title").and_downcast::<gtk::Label>().map(|title| title.label().into())
}

fn delete(w: &World, at: i32) {
    let row = list(w).row_at_index(at).unwrap();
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
    assert!(["Hello Ada", "Newer", "two"].iter().all(|text| labels.iter().any(|label| label == text)) && !labels.iter().any(|label| label == "one"));
    assert!(tick.has_focus() && ticks()[20] == tick, "the box focused was drawn again");
    assert!(!tick.is_active(), "it was saved unticked");
    assert!((adjustment.value() - at).abs() < f64::from(EPSILON), "it scrolled from {at} to {}", adjustment.value());

    section(&w, "Agents");
    assert!(shown(&w).is_some(), "Agents closed it");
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
    let sent = || w.services.history.page("current", None, 1).entries.iter().any(|entry| entry.said == "Google");
    wait_for(sent, "the answer in the open conversation");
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

/// ART-4, ART-5
pub(super) fn an_older_version_is_only_read_till_restored(_: &World) -> Result<(), String> {
    let w = artifacts_world();
    save(&w, "a", "First", "", json!({"type": "check", "text": "one", "done": false}));
    open(&w, 0);
    let view = shown(&w).unwrap();
    let versions = first_of::<gtk::DropDown>(&view).unwrap();
    let restore = find(&view, "primary").and_downcast::<gtk::Button>().unwrap();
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
    walk(&w.card, &w.card, &mut problems);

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
