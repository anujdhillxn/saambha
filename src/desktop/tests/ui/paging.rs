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
        for i in 0..40 {
            std::fs::write(dir.join(format!("tasks/task-{i:02}.session")), "").unwrap();
        }
        std::fs::write(dir.join(format!("tasks/{TASK}.session")), (0..30).map(|i| format!("run{i:02}\n")).collect::<String>()).unwrap();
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

/// A paginator, driven as a person would.
struct Pager(gtk::Widget);

impl Pager {
    /// The one of the sidebar's [list], below any in it.
    fn of_list(list: &gtk::ListBox) -> Pager {
        let root = list.ancestor(gtk::ScrolledWindow::static_type()).unwrap().parent().unwrap();
        Pager(all(&root, "pager").pop().unwrap())
    }

    fn step(&self, tooltip: &str) -> gtk::Button {
        button(&self.0, tooltip).and_downcast().unwrap_or_else(|| panic!("no {tooltip}"))
    }

    fn place(&self) -> (usize, usize) {
        let label = labels_in(&self.0).join("");
        let (page, pages) = label.split_once(" / ").unwrap_or_else(|| panic!("{label:?}"));
        (page.parse().unwrap(), pages.parse().unwrap())
    }

    /// Checks which ways it goes, on the page it's on.
    fn check(&self, problems: &mut Vec<String>) {
        let ((page, pages), previous, next) = (self.place(), self.step("Previous").is_sensitive(), self.step("Next").is_sensitive());
        if (previous, next) != (page > 1, page < pages) || self.0.get_visible() != (pages > 1) {
            problems.push(format!("page {page} of {pages}: Previous {previous}, Next {next}, shown {}", self.0.get_visible()));
        }
    }
}

/// Checks that [list] fills the height it has: all its rows in view, with no room for another.
fn check_filled(list: &gtk::ListBox, problems: &mut Vec<String>) {
    let Pager(pager) = Pager::of_list(list);
    let view = list.ancestor(gtk::ScrolledWindow::static_type()).unwrap().height();
    let (rows, taken) = (rows(list), list.measure(gtk::Orientation::Vertical, list.width()).1);
    let row = rows.last().unwrap().measure(gtk::Orientation::Vertical, -1).1;
    if taken > view || (pager.get_visible() && taken + row <= view) {
        problems.push(format!("{} rows take {taken}px of {view}px, {row}px each", rows.len()));
    }
}

/// CHAT-36, TASK-4: the sidebar's lists come in pages that fill its height, whatever that is.
pub(super) fn sidebar_lists_come_in_pages_that_fit() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
    for (section, total) in [(0, 66), (1, 41)] {
        click(&shown_children(&find(&w.card, "rail").unwrap())[section]);
        settle(&w);
        lay_out(&w, 1048);
        let list = list(&w, section);
        let pager = Pager::of_list(&list);
        let (first, pages) = pager.place();
        if first != 1 || pages < 2 { problems.push(format!("list {section} opens on page {first} of {pages}")); }
        let mut seen = 0;
        for page in 1..=pages {
            allocate(&w);
            if pager.place() != (page, pages) { problems.push(format!("{:?}, not page {page} of {pages}", pager.place())); }
            pager.check(&mut problems);
            if page < pages { check_filled(&list, &mut problems); }
            walk(&w.card, &w.card, &mut problems);
            seen += rows(&list).len();
            pager.step("Next").emit_clicked();
        }
        if seen != total { problems.push(format!("{seen} rows of {total} over the pages of list {section}")); }

        // On the last page, a taller list has fewer pages and a shorter one more: it stays within them.
        lay_out(&w, 500);
        let shorter = pager.place();
        if shorter.0 != pages || shorter.1 <= pages { problems.push(format!("shorter, it's on {shorter:?}, from {pages}")); }
        check_filled(&list, &mut problems);
        for _ in pages..shorter.1 { pager.step("Next").emit_clicked(); }
        lay_out(&w, 1048);
        if pager.place() != (pages, pages) { problems.push(format!("taller again, it's on {:?}, not the last of {pages}", pager.place())); }
        for _ in 0..pages { pager.step("Previous").emit_clicked(); }
        if pager.place() != (1, pages) { problems.push(format!("back to {:?}", pager.place())); }
        lay_out(&w, 60);
        let view = list.ancestor(gtk::ScrolledWindow::static_type()).unwrap().height();
        let row = rows(&list).first().map_or(0, |r| r.measure(gtk::Orientation::Vertical, -1).1);
        if view < row { if rows(&list).len() != 1 { problems.push(format!("{} rows with no room for one", rows(&list).len())); } } else { check_filled(&list, &mut problems); }
        lay_out(&w, 1048);
    }
    report(problems)
}

/// CHAT-8, CHAT-36: a pinned conversation leads the first page; every page's rows are under their heading, and all in view.
pub(super) fn pinned_conversations_lead_the_first_page() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
    w.panel.toggle_pin("chat00");
    allocate(&w);
    let list = list(&w, 0);
    let headings = || all(list.upcast_ref(), "section-label").iter().flat_map(labels_in).collect::<Vec<_>>();
    if headings() != ["Pinned", "Recent"] { problems.push(format!("the first page has {:?}", headings())); }
    check_filled(&list, &mut problems);
    Pager::of_list(&list).step("Next").emit_clicked();
    allocate(&w);
    if headings() != ["Recent"] { problems.push(format!("the second page has {:?}", headings())); }
    check_filled(&list, &mut problems);
    report(problems)
}

/// CHAT-19: a parent's subtasks show at once, without gathering the view again and leaving the other rows as they
/// were, the newest first, ten at a time.
pub(super) fn a_conversations_subtasks_unfold_in_place() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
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
    let pager = Pager(find(unfolded[11].upcast_ref(), "pager").unwrap());
    let mut counts = Vec::new();
    for page in 1..=3 {
        if pager.place() != (page, 3) { problems.push(format!("{:?}, not subtask page {page} of 3", pager.place())); }
        pager.check(&mut problems);
        counts.push(nested().len());
        pager.step("Next").emit_clicked();
    }
    if counts != [10, 10, 3] { problems.push(format!("subtasks by page: {counts:?}")); }
    let last = opens(3);
    if last.as_deref() != Some("sub00") { problems.push(format!("the last subtask is {last:?}")); }

    click(&toggle);
    if chevron() != "▸" { problems.push(format!("folded away again, the toggle shows {}", chevron())); }
    if rows(&list) != before { problems.push("folded away, the list isn't as it was".into()); }
    report(problems)
}

/// TASK-3, TASK-5: a task's runs come the newest first in pages that fit the view, a run's subtasks ten at a time.
pub(super) fn a_tasks_runs_come_in_pages() -> Result<(), String> {
    let mut problems = Vec::new();
    let w = full_world();
    click(&shown_children(&find(&w.card, "rail").unwrap())[1]);
    settle(&w);
    list(&w, 1).row_at_index(0).unwrap().emit_activate();
    settle(&w);
    lay_out(&w, 1048);
    let chat = find(&main_widget(&w), "chat").unwrap();
    let scroller = chat.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap();
    let pager = Pager(all(&chat, "pager").pop().unwrap());
    let runs = || all(&chat, "task-run").into_iter().filter(|run| !run.has_css_class("task-subtask")).flat_map(|run| labels_in(&run)).filter(|label| label != "ok" && label != "Finished").collect::<Vec<_>>();
    let shown = |class: &str| all(&chat, class).into_iter().filter(|widget| shown_in(widget, &w.card)).count();
    let mut seen = Vec::new();
    let pages = pager.place().1;
    for page in 1..=pages {
        allocate(&w);
        if pager.place() != (page, pages) { problems.push(format!("{:?}, not page {page} of {pages}", pager.place())); }
        pager.check(&mut problems);
        let (view, taken) = (scroller.height(), chat.measure(gtk::Orientation::Vertical, chat.width()).1);
        let run = all(&chat, "task-run").pop().unwrap().measure(gtk::Orientation::Vertical, -1).1 + theme::SPACE_S;
        if taken > view || (page < pages && taken + run <= view) { problems.push(format!("page {page} takes {taken}px of {view}px, {run}px a run")); }
        walk(&w.card, &w.card, &mut problems);
        seen.extend(runs());
        pager.step("Next").emit_clicked();
    }
    if pages < 2 || seen.len() != 30 { problems.push(format!("{} runs of 30 over {pages} pages", seen.len())); }

    lay_out(&w, 500);
    if pager.place().1 <= pages { problems.push(format!("shorter, it still has {:?}", pager.place())); }
    lay_out(&w, 1048);
    for _ in 0..pages { pager.step("Previous").emit_clicked(); }
    if find(&chat, "task-subtask").is_some() { problems.push("the newest run's subtasks aren't folded away".into()); }
    click(&find(&chat, "accordion-toggle").ok_or("  the newest run, with subtasks, isn't on the first page")?);
    let nested = Pager(find(&chat, "pager").unwrap());
    allocate(&w);
    walk(&w.card, &w.card, &mut problems);
    if scroller.vadjustment().value() != 0.0 { problems.push("unfolding scrolled the view".into()); }
    let first = shown("task-subtask");
    nested.check(&mut problems);
    nested.step("Next").emit_clicked();
    nested.check(&mut problems);
    if (first, shown("task-subtask"), nested.place()) != (10, 2, (2, 2)) {
        problems.push(format!("{first} subtasks, then {} on {:?}", shown("task-subtask"), nested.place()));
    }
    click(&all(&chat, "task-subtask")[1]);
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
