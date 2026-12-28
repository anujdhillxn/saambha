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

    let db = rusqlite::Connection::open(world._dir.path().join("saambha.sqlite3")).unwrap();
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

/// COMP-6: a live ref's update changes only the widgets of what differs, so the chat stays where it's
/// scrolled to and the box that has the focus keeps it, without telling of ticks that are the file's.
pub(super) fn updating_a_live_ref_keeps_the_scroll_and_focus(world: &World) -> Result<(), String> {
    with_live_cards(world, |live| {
        let mut cards: Vec<_> = (0..CARDS).map(|i| live_card(i, false)).collect();
        let (boxes, at) = (live.boxes(), live.scroll_to_and_focus(FOCUSED));
        let mut problems = Vec::new();
        cards[1] = live_card(1, true);
        cards[CARDS - 1] = live_card(CARDS - 1, true);
        live.update(&stack(&cards));
        problems.extend(live.moved_from(at));
        if live.boxes() != boxes || !boxes[1].is_active() || !boxes[CARDS - 1].is_active() {
            problems.push("the cards weren't changed in place".into());
        }
        // Without its first card, the others are the same ones a place up.
        cards.remove(0);
        live.update(&stack(&cards));
        if live.boxes() != boxes[1..] {
            problems.push("the cards that stayed were drawn again".into());
        }
        problems.extend(live.focus_went_from(&boxes[FOCUSED]));
        boxes[FOCUSED].set_active(true);
        cards[FOCUSED - 1] = live_card(FOCUSED, true);
        wait_for(|| live.keeps(&stack(&cards)), "the tick to be kept where the card is");
        problems
    })
}

/// COMP-6: the chat stays where it's scrolled to as a live ref's update takes away what has the focus.
pub(super) fn removing_a_live_refs_focused_card_keeps_the_scroll(world: &World) -> Result<(), String> {
    with_live_cards(world, |live| {
        let mut cards: Vec<_> = (0..CARDS).map(|i| live_card(i, false)).collect();
        let at = live.scroll_to_and_focus(FOCUSED);
        cards.remove(FOCUSED);
        live.update(&stack(&cards));
        live.moved_from(at).into_iter().collect()
    })
}

/// COMP-6: a live ref's cards keep their widgets, and the focus, as what they're in goes from a stack to a
/// grid and back.
pub(super) fn a_live_refs_stack_becomes_a_grid_and_back_with_the_focus_kept(world: &World) -> Result<(), String> {
    with_live_cards(world, |live| {
        let cards: Vec<_> = (0..CARDS).map(|i| live_card(i, false)).collect();
        let (boxes, at) = (live.boxes(), live.scroll_to_and_focus(FOCUSED));
        let mut problems = Vec::new();
        // Of one column first, as tall as the stack, so the chat has no reason to scroll.
        for (columns, beside) in [(Some(1), false), (Some(2), true), (None, false)] {
            let now = columns.map_or_else(|| stack(&cards), |columns| json!({"type": "grid", "columns": columns, "children": cards}));
            live.update(&now);
            if columns == Some(1) {
                problems.extend(live.moved_from(at));
            }
            if live.boxes() != boxes {
                problems.push(format!("the cards were drawn again for {columns:?} columns"));
            }
            problems.extend(live.focus_went_from(&boxes[FOCUSED]));
            let [first, second] = [0, 1].map(|i| bounds(&boxes[i], &live.shown));
            if (first.y() == second.y()) != beside {
                problems.push(format!("{columns:?} columns put the first two boxes at {} and {}", show(&first), show(&second)));
            }
        }
        problems
    })
}

/// More than the chat has room for.
const CARDS: usize = 40;
/// With cards after it, so that one can go without the chat's end coming into view.
const FOCUSED: usize = CARDS - 3;

fn live_card(i: usize, done: bool) -> serde_json::Value {
    json!({"type": "card", "title": format!("Card {i}"), "check": {"done": done}, "body": "Some more about it"})
}

fn stack(children: &[serde_json::Value]) -> serde_json::Value {
    json!({"type": "stack", "children": children})
}

/// A live ref of cards, the chat's last reply, in a window.
struct Live<'a> {
    world: &'a World,
    file: std::path::PathBuf,
    db: rusqlite::Connection,
    id: i64,
    shown: gtk::Widget,
    scroller: gtk::ScrolledWindow,
}

/// What [check] finds wrong with a live ref of CARDS cards.
fn with_live_cards(world: &World, check: impl Fn(&Live) -> Vec<String>) -> Result<(), String> {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let folder = world._dir.path().join(".local/share/saambha/out");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("cards.json");
    std::fs::write(&file, stack(&(0..CARDS).map(|i| live_card(i, false)).collect::<Vec<_>>()).to_string()).unwrap();
    let reply = json!({"reply": {"type": "ref", "path": file, "live": true}});
    let details = reply::check(&reply.to_string(), &reply::rules(&[], &folder, std::sync::Arc::new(json_blocks::ActionRegistry::default)))?.details;
    let db = rusqlite::Connection::open(world._dir.path().join("saambha.sqlite3")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let id = replied(&db, &details);
    world._window.present();
    wait_for(|| world._window.is_mapped(), "window to map");
    world.panel.show(None);
    settle(world);
    let shown = all(&world.card, "ui").pop().ok_or("the reply isn't drawn")?;
    let scroller = shown.ancestor(gtk::ScrolledWindow::static_type()).and_downcast().unwrap();
    let live = Live { world, file, db, id, shown, scroller };
    live.lay_out();

    let problems = check(&live);

    live.db.execute("DELETE FROM exchanges WHERE id = ?1", [id]).unwrap();
    world.panel.show(Some(&world.busy));
    settle(world);
    world.panel.focus();
    world._window.set_visible(false);
    show_listing(world, listed);
    report(problems)
}

impl Live<'_> {
    fn boxes(&self) -> Vec<gtk::CheckButton> {
        all(&self.shown, "ui-done").into_iter().map(|w| w.downcast().unwrap()).collect()
    }

    /// Whether the history has [component] as what the ref shows.
    fn keeps(&self, component: &serde_json::Value) -> bool {
        let details: String = self.db.query_row("SELECT details FROM exchanges WHERE id = ?1", [self.id], |row| row.get(0)).unwrap();
        let Some(Component::Slot(slot)) = json_blocks::saved::from_json(&details) else { panic!("{details} isn't a ref") };
        *slot.snapshot == serde_json::from_value(component.clone()).unwrap()
    }

    /// Has the window lay out and paint what changed, and the chat scroll as it will for it.
    fn lay_out(&self) {
        let clock = self.scroller.frame_clock().expect("a window shown");
        let painted = Rc::new(Cell::new(false));
        let handler = clock.connect_after_paint(glib::clone!(#[strong] painted, move |_| painted.set(true)));
        self.scroller.queue_draw();
        wait_for(|| painted.get() && !glib::MainContext::default().pending(), "the chat to be laid out");
        clock.disconnect(handler);
    }

    /// Scrolls till card [i] is the last in view, and focuses its box: where that is.
    fn scroll_to_and_focus(&self, i: usize) -> f64 {
        let tick = &self.boxes()[i];
        let card = tick.ancestor(gtk::Box::static_type()).and_then(|top| top.parent()).unwrap();
        let adjustment = self.scroller.vadjustment();
        let bottom = bounds(&card, self.scroller.upcast_ref()).bottom_right().y();
        let at = adjustment.value() + f64::from(bottom) - adjustment.page_size();
        assert!(at > adjustment.lower(), "the cards fit in the chat");
        adjustment.set_value(at);
        tick.grab_focus();
        self.lay_out();
        at
    }

    /// Writes [component] to the file and waits till it's drawn, kept and laid out.
    fn update(&self, component: &serde_json::Value) {
        let next = self.file.with_extension("next");
        std::fs::write(&next, component.to_string()).unwrap();
        std::fs::rename(&next, &self.file).unwrap();
        wait_for(|| self.keeps(component), "the update to be kept, once drawn");
        self.lay_out();
    }

    fn moved_from(&self, at: f64) -> Option<String> {
        let now = self.scroller.vadjustment().value();
        ((now - at).abs() > f64::from(EPSILON)).then(|| format!("the chat scrolled from {at} to {now}"))
    }

    fn focus_went_from(&self, tick: &gtk::CheckButton) -> Option<String> {
        let focus = RootExt::focus(&self.world._window);
        (!tick.has_focus()).then(|| format!("the focus went from its box to {:?}", focus.map(|focus| name(&focus))))
    }
}

/// COMP-6: whatever a slot held, once refilled it looks, and tells of ticks, as if it had been drawn that
/// way, and the refill itself triggers nothing.
pub(super) fn a_slot_refilled_is_as_if_drawn_afresh(_: &World) -> Result<(), String> {
    let told = Rc::<std::cell::RefCell<Vec<String>>>::default();
    let slot = |snapshot: &serde_json::Value| -> json_blocks::Slot {
        serde_json::from_value(json!({"snapshot": snapshot})).unwrap()
    };
    let draw = |snapshot: &serde_json::Value| {
        let handle = Rc::new(std::cell::RefCell::new(None));
        let host = json_blocks_gtk::Host {
            theme: theme::blocks(),
            done: Box::new(glib::clone!(#[strong] told, move |path, done| told.borrow_mut().push(format!("{path:?} {done}")))),
            choose: Box::new(|_, _, _| {}),
            changed: Box::new(|_, _| {}),
            act: Box::new(glib::clone!(#[strong] told, move |action, given, _| told.borrow_mut().push(format!("{action} {given}")))),
            slot: Box::new(glib::clone!(#[strong] handle, move |_, drawn| { handle.replace(Some(drawn)); })),
        };
        let root = Component::Stack { direction: Default::default(), children: vec![Component::Text { text: "$ok $name".into() }, Component::Slot(slot(snapshot))] };
        (json_blocks_gtk::draw(&root, &Rc::new(host)), handle.take().unwrap())
    };
    let check = |text: &str, done: bool| json!({"type": "check", "text": text, "done": done, "action": "a"});
    let input = |id: &str, value: &str| json!({"type": "input", "id": id, "value": value, "placeholder": "Name"});
    let full = json!({"type": "card", "title": "A $name", "subtitle": "$ok", "link": "https://x.org", "id": "ok", "check": {"done": true, "action": "a"},
        "tags": ["x", "y"], "fields": {"K": "V"}, "body": "**B** $name", "children": [input("name", "Ada"), check("in it", false)]});
    let table = |cell: &str| json!({"type": "table", "columns": ["A"], "rows": [[cell]]});
    let chart = |title: &str, series: &[&str]| json!({"type": "chart", "title": title, "labels": ["a", "b"],
        "series": series.iter().map(|name| json!({"name": name, "values": [1, null]})).collect::<Vec<_>>()});
    let button = |label: &str, tone: &str| json!({"type": "button", "label": label, "action": "a", "tone": tone});
    let snapshots = [
        json!({"type": "text", "text": "One"}),
        json!({"type": "text", "text": "$name two"}),
        json!({"type": "text", "text": "One\n\n| A | $name |\n|---|--:|\n| 1 | $name |\n| 2 |\n\nTwo"}),
        json!({"type": "text", "text": "| A | B |\n|---|--:|\n| 2 | 3 |\n\n| C |\n|:-:|"}),
        json!({"type": "card", "title": "Bare", "body": "One\n\n| A |\n|---|\n| $ok |"}),
        check("One", false), check("", true),
        full.clone(),
        json!({"type": "card", "title": "Bare"}),
        json!({"type": "card", "title": "A", "id": "ok", "check": {"done": false}, "body": "Only", "children": [check("in it", true)]}),
        stack(&[check("A", false), full.clone(), check("B", true), input("other", "Ada")]),
        stack(&[full.clone(), check("B", false), input("other", "Grace"), check("C", true), table("1")]),
        json!({"type": "stack", "direction": "horizontal", "children": [check("C", false), check("A", false), table("2")]}),
        stack(&[json!({"type": "table", "columns": ["A"], "rows": [["3"], ["2"], ["**1**"]]}), chart("Load", &["CPU", "GPU"])]),
        stack(&[json!({"type": "table", "columns": ["A"], "rows": []}), chart("", &["CPU"])]),
        stack(&[json!({"type": "table", "columns": ["B", "C"], "rows": [["1", "2"]]}), chart("Heat", &["A", "B", "C"])]),
        json!({"type": "grid", "columns": 1, "children": []}),
        json!({"type": "grid", "columns": 2, "children": [check("A", false), button("Go", "good"), check("B", false)]}),
        json!({"type": "grid", "columns": 3, "children": [button("Stop", "bad"), check("B", true), check("A", false), check("D", false)]}),
        json!({"type": "list", "items": ["one", check("A", false), {"type": "badge", "text": "$name", "tone": "warn"}, "two"]}),
        json!({"type": "list", "items": [{"type": "badge", "text": "new"}, "two", "three", check("A", true), {"type": "input", "value": "x"}]}),
    ];
    let mut problems = Vec::new();
    for from in &snapshots {
        for to in &snapshots {
            let ((refilled, handle), (fresh, _kept)) = (draw(from), draw(to));
            // As it was used.
            all(&refilled, "ui-done").iter().for_each(|w| { let w = w.downcast_ref::<gtk::CheckButton>().unwrap(); w.set_active(!w.is_active()) });
            told.take();
            handle.refill(&slot(to));
            if !told.borrow().is_empty() {
                problems.push(format!("from {from} to {to} told of {:?}", told.take()));
            }
            let use_it = |root: &gtk::Widget| {
                let looked = looks(root);
                all(root, "ui-done").iter().for_each(|w| { let w = w.downcast_ref::<gtk::CheckButton>().unwrap(); w.set_active(!w.is_active()) });
                all(root, "ui-input").iter().for_each(|w| { let w = w.downcast_ref::<gtk::Entry>().unwrap(); w.set_text("typed"); w.emit_activate() });
                all(root, "ui-button").iter().for_each(|w| w.downcast_ref::<gtk::Button>().unwrap().emit_clicked());
                (looked, told.take(), looks(root))
            };
            let (is, should) = (use_it(&refilled), use_it(&fresh));
            if is != should {
                problems.push(format!("from {from} to {to}:\n{is:#?}\nnot\n{should:#?}"));
            }
        }
    }
    report(problems)
}

/// COMP-22
pub(super) fn markdown_tables_are_grids_that_change_in_place(_: &World) -> Result<(), String> {
    let handle = Rc::new(std::cell::RefCell::new(None));
    let host = json_blocks_gtk::Host {
        theme: theme::blocks(),
        done: Box::new(|_, _| {}),
        choose: Box::new(|_, _, _| {}),
        changed: Box::new(|_, _| {}),
        act: Box::new(|_, _, _| {}),
        slot: Box::new(glib::clone!(#[strong] handle, move |_, drawn| { handle.replace(Some(drawn)); })),
    };
    let slot = |rows: &str| -> json_blocks::Slot {
        let text = format!("Before\n\n| Item | Middle | Price |\n|---|:-:|--:|\n{rows}\n\nAfter");
        serde_json::from_value(json!({"snapshot": {"type": "text", "text": text}})).unwrap()
    };
    let input: Component = serde_json::from_value(json!({"type": "input", "id": "name", "value": "Ada"})).unwrap();
    let root = Component::Stack { direction: Default::default(), children: vec![input, Component::Slot(slot("| **a** | $name | 1 |\n| b |"))] };
    let shown = json_blocks_gtk::draw(&root, &Rc::new(host));
    let window = gtk::Window::builder().child(&shown).default_width(theme::CONVERSATION_WIDTH).build();
    window.present();
    let labels = |class: &str| all(&shown, class).into_iter().map(|w| w.downcast::<gtk::Label>().unwrap()).collect::<Vec<_>>();
    let texts = |class: &str| labels(class).iter().map(|label| label.text().to_string()).collect::<Vec<_>>();
    wait_for(|| shown.height() > 0, "the text to be laid out");

    assert_eq!((texts("ui-text"), texts("ui-heading")), (vec!["Before".to_string(), "After".into()], vec!["Item".to_string(), "Middle".into(), "Price".into()]));
    assert_eq!(texts("ui-cell"), ["a", "Ada", "1", "b", "", ""]);
    for row in [labels("ui-heading"), labels("ui-cell")[..3].to_vec()] {
        assert_eq!(row.iter().map(gtk::Label::xalign).collect::<Vec<_>>(), [0.0, 0.5, 1.0]);
    }
    let (table, text) = (find(&shown, "ui-table").unwrap(), labels("ui-text"));
    let [before, grid, after] = [text[0].upcast_ref(), &table, text[1].upcast_ref()].map(|widget| bounds(widget, &shown));
    let mut problems = Vec::new();
    if before.y() + before.height() > grid.y() || grid.y() + grid.height() > after.y() {
        problems.push(format!("the table at {grid:?} isn't between {before:?} and {after:?}"));
    }
    walk(&shown, &shown, &mut problems);

    let was = labels("ui-cell");
    all(&shown, "ui-input")[0].downcast_ref::<gtk::Entry>().unwrap().set_text("a | *b*");
    assert_eq!(texts("ui-cell"), ["a", "a | *b*", "1", "b", "", ""]);
    handle.take().unwrap().refill(&slot("| c | 3 | |\n| **a** | $name | 2 |"));
    assert_eq!(texts("ui-cell"), ["c", "3", "", "a", "a | *b*", "2"]);
    assert!(labels("ui-cell")[3..] == was[..3] && find(&shown, "ui-table").unwrap() == table, "the row that stays was drawn again");
    window.close();
    report(problems)
}

/// All that shows of [widget], a line for each under it.
fn looks(widget: &gtk::Widget) -> Vec<String> {
    let mut classes = widget.css_classes();
    classes.sort();
    let mut line = format!("{} {classes:?} {}", widget.type_().name(), widget.hexpands());
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        line += &format!(" {:?}", label.label());
    } else if let Some(check) = widget.downcast_ref::<gtk::CheckButton>() {
        line += &format!(" {}", check.is_active());
    } else if let Some(entry) = widget.downcast_ref::<gtk::Entry>() {
        line += &format!(" {:?} {:?}", entry.text(), entry.placeholder_text());
    } else if let Some(row) = widget.downcast_ref::<gtk::Box>() {
        line += &format!(" {:?} {} {}", row.orientation(), row.spacing(), row.is_homogeneous());
    }
    if let Some(grid) = widget.parent().and_downcast::<gtk::Grid>() {
        line += &format!(" {:?}", grid.query_child(widget));
    }
    let children = std::iter::successors(widget.first_child(), |child| child.next_sibling());
    std::iter::once(line).chain(children.flat_map(|child| looks(&child)).map(|line| format!("  {line}"))).collect()
}

/// COMP-7, COMP-8, COMP-9: what inputs, checks and choices hold shows in the message's text as it changes,
/// and goes to the skills' actions they and buttons trigger.
pub(super) fn what_is_typed_and_ticked_shows_and_reaches_actions(world: &World) -> Result<(), String> {
    let skill = world._dir.path().join("skills/jobs");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: jobs\ndescription: Jobs\nactions:\n  mark: [sh, mark.sh]\n---\n").unwrap();
    std::fs::write(skill.join("mark.sh"), "cat > next; mv next given\n").unwrap();
    let skills = std::collections::BTreeMap::from([("jobs".into(), skill.clone())]);
    let actions = std::sync::Arc::new(move || saambha::skill_scripts::actions(&skills, Duration::from_secs(5)));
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
            {"id": "card", "type": "card", "title": "For $name", "subtitle": "$name's", "body": "`$name`", "check": {"done": false, "action": "jobs.mark", "inputs": ["card"]},
             "children": [{"type": "input", "placeholder": "In a card"}]},
            {"type": "button", "label": "Go", "action": "jobs.mark"}]}]});
    let details = reply::check(&reply.to_string(), &reply::rules(&[], &skill, actions))?.details;
    let db = rusqlite::Connection::open(world._dir.path().join("saambha.sqlite3")).unwrap();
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

/// Runs the main loop for longer than a change to a file, or a pause in typing, takes to be told of and acted on.
pub(super) fn linger() {
    let start = Instant::now();
    wait_for(|| start.elapsed() > Duration::from_millis(500), "half a second");
}
