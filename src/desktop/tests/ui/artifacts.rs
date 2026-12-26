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

/// A skill whose "list" says what it's given in runs, then prints jobs.json, and whose "mark" copies next.json there;
/// while there's a file "broken", both fail.
fn jobs_skill(w: &World, jobs: serde_json::Value) -> std::path::PathBuf {
    let skill = w._dir.path().join("skills/jobs");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: jobs\ndescription: Jobs\nactions:\n  list: [sh, list.sh]\n  mark: [sh, mark.sh]\n---\n").unwrap();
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
