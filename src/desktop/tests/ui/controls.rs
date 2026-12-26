use super::*;

/// CHAT-24: sample the empty space at the centre of each row, away from the label and check.
pub(super) fn dropdown_selection_is_gray() {
    use gtk::cairo::{Context, Format, ImageSurface};
    let picker = gtk::DropDown::from_strings(&["low", "high"]);
    let window = gtk::Window::builder().child(&picker).default_width(theme::CONVERSATION_WIDTH).build();
    window.present();
    let popover = first_of::<gtk::Popover>(picker.upcast_ref()).unwrap();
    popover.popup();
    let list = first_of::<gtk::ListView>(popover.upcast_ref()).unwrap();
    wait_for(|| shown_children(list.upcast_ref()).len() == 2, "two dropdown rows");
    let rows = shown_children(list.upcast_ref());
    for (row, expected) in rows.iter().zip([theme::CONTROL_HOVER, theme::SURFACE_DEEP]) {
        let (width, height) = (row.width() as f64, row.height() as f64);
        let snapshot = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(row)).snapshot(&snapshot, width, height);
        let mut pixel = ImageSurface::create(Format::ARgb32, 1, 1).unwrap();
        let cr = Context::new(&pixel).unwrap();
        cr.translate(-width / 2., -height / 2.);
        snapshot.to_node().unwrap().draw(&cr);
        drop(cr);
        let gray = (expected.red * 255.).round() as u8;
        assert_eq!(&pixel.data().unwrap()[..3], &[gray; 3]);
    }
    window.close();
}

/// CHAT-11, AGENT-4: the same controls in the conversation menu and Settings → Harnesses.
fn check_picks(root: &gtk::Widget) -> Result<(), String> {
    let segments = find(root, "harness-segments").ok_or("  missing harness segments")?;
    let segment = first_of::<gtk::ToggleButton>(&segments).ok_or("  missing harness toggle")?;
    if !segment.is_active() || segment.label().as_deref() != Some("builtin") {
        return Err("  builtin isn't the active harness segment".into());
    }
    let rows = all(root, "choice");
    let choices: Vec<_> = rows.iter().map(|row| first_of::<gtk::Label>(row).unwrap().label().to_string()).collect();
    if choices != ["gemma4:e4b", "gemma4:12b-it-qat"] {
        return Err(format!("  the model list offers {choices:?}"));
    }
    for (index, row) in rows.iter().enumerate() {
        if first_of::<gtk::Label>(row).unwrap().xalign() != 0.0 {
            return Err(format!("  the choice {:?} isn't on the left", choices[index]));
        }
        if row.downcast_ref::<gtk::ToggleButton>().map(|b| b.is_active()) != Some(index == 0) {
            return Err(format!("  wrong selected state for {:?}", choices[index]));
        }
    }
    Ok(())
}

pub(super) fn the_models_pop_up_over_the_panel(world: &World) -> Result<(), String> {
    let model = find(&world.card, "model").unwrap();
    let popup = first_of::<gtk::Popover>(&model).ok_or("  the models aren't in a popup on the model button")?;
    check_picks(popup.upcast_ref())?;
    if let Some(off) = all(popup.upcast_ref(), "heading").iter().find(|h| h.halign() != gtk::Align::Center) {
        return Err(format!("  the heading {:?} isn't centred", off.downcast_ref::<gtk::Label>().unwrap().label()));
    }
    let Some(slider) = first_of::<gtk::Scale>(popup.upcast_ref()) else { return Err("  there's no effort slider".into()) };
    if (slider.adjustment().upper(), slider.value()) != (3.0, 0.0) {
        return Err(format!("  the effort slider runs to {} and is at {}, not 4 efforts at \"off\"", slider.adjustment().upper(), slider.value()));
    }
    // Nothing of it in the panel: the card is the size it was placed at whether it's open or not.
    let (_, natural, _, _) = world.card.measure(gtk::Orientation::Horizontal, -1);
    if natural != world.placed.get().0 {
        return Err(format!("  the card asks for {natural} wide with the models in it"));
    }
    Ok(())
}

pub(super) fn the_header_names_the_conversation(world: &World) -> Result<(), String> {
    let title = find(&find(&world.card, "header").unwrap(), "title").unwrap().downcast::<gtk::Label>().unwrap().label();
    if title != "play some music" {
        return Err(format!("  the header says {title:?}, not the current conversation's \"play some music\""));
    }
    Ok(())
}

/// CHAT-10: the rail's buttons, top to bottom, open the sidebar on their section, the active one leaves
/// it open, and only the header's toggle closes it, opening it again on the section last shown; Logs,
/// above Settings, changes neither.
pub(super) fn the_rail_picks_the_sidebars_section(world: &World) -> Result<(), String> {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let mut problems = Vec::new();
    let rail = find(&world.card, "rail").unwrap();
    let buttons = shown_children(&rail);
    let names: Vec<String> = buttons.iter().filter_map(|b| b.tooltip_text()).map(|t| t.split(':').next().unwrap().to_string()).collect();
    if names != ["Conversations", "Tasks", "Artifacts", "Agents", "Logs", "Settings"] {
        problems.push(format!("the rail has {names:?}"));
    }
    let tops: Vec<f32> = buttons.iter().map(|b| bounds(b, &world.card).y()).collect();
    if !tops.is_sorted() {
        problems.push(format!("the rail's buttons aren't top to bottom: {tops:?}"));
    }
    let header = bounds(&find(&world.card, "header").unwrap(), &world.card);
    if tops.first().is_some_and(|top| *top < header.y() + header.height()) {
        problems.push("the rail's buttons aren't below the header".to_string());
    }
    let state = || {
        let open = find(&world.card, "sidebar").unwrap().get_visible();
        let title = all(&world.card, "sidebar-title").into_iter().find(|t| shown_in(t, &world.card))
            .and_then(|t| t.downcast::<gtk::Label>().ok()).map(|t| t.label().to_string());
        let on: Vec<usize> = buttons.iter().enumerate().filter(|(_, b)| b.has_css_class("on")).map(|(i, _)| i).collect();
        (open, if open { title } else { None }, on)
    };
    let click = |widget: &gtk::Widget| {
        widget.clone().downcast::<gtk::Button>().unwrap().emit_clicked();
        show_listing(world, find(&world.card, "sidebar").unwrap().get_visible());
    };
    let section = |i: usize, name: &str| (true, Some(name.to_string()), vec![i]);
    show_listing(world, false);
    let header_toggle = find(&world.card, "header").and_then(|bar| bar.first_child()).unwrap();
    for (what, clicked, expected) in [
        ("Tasks", &buttons[1], section(1, "Tasks")),
        ("Artifacts", &buttons[2], section(2, "Artifacts")),
        ("Agents", &buttons[3], section(3, "Agents")),
        ("Agents again", &buttons[3], section(3, "Agents")),
        ("the header's toggle", &header_toggle, (false, None, vec![])),
        ("the header's toggle again", &header_toggle, section(3, "Agents")),
        ("Logs", &buttons[4], section(3, "Agents")),
        ("Settings", &buttons[5], section(5, "Settings")),
        ("Conversations", &buttons[0], section(0, "Conversations")),
    ] {
        click(clicked);
        if state() != expected {
            problems.push(format!("after clicking {what}, the sidebar is {:?}, not {expected:?}", state()));
        }
    }
    show_listing(world, listed);
    report(problems)
}

/// CHAT-21 through CHAT-23: the pages replace the conversation, with their controls on its left edge.
pub(super) fn settings_lists_its_pages_and_shows_the_picked_one(world: &World) -> Result<(), String> {
    fn labels(widget: &gtk::Widget, found: &mut Vec<String>) {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() && widget.get_visible() { found.push(label.label().to_string()); }
        let mut child = widget.first_child();
        while let Some(c) = child { labels(&c, found); child = c.next_sibling(); }
    }
    fn buttons(widget: &gtk::Widget) -> usize {
        let mut n = usize::from(widget.is::<gtk::Button>());
        let mut child = widget.first_child();
        while let Some(c) = child { n += buttons(&c); child = c.next_sibling(); }
        n
    }
    world._window.present();
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let mut problems = Vec::new();
    let rail = shown_children(&find(&world.card, "rail").unwrap());
    rail[5].clone().downcast::<gtk::Button>().unwrap().emit_clicked();
    show_listing(world, true);
    let sidebar = find(&world.card, "sidebar").unwrap();
    let list = find(&sidebar, "settings-list").unwrap();
    let rows: Vec<gtk::ListBoxRow> = {
        let mut rows = Vec::new();
        let mut child = list.first_child();
        while let Some(c) = child { if let Ok(row) = c.clone().downcast::<gtk::ListBoxRow>() { rows.push(row); } child = c.next_sibling(); }
        rows
    };
    let names: Vec<String> = rows.iter().map(|r| { let mut l = Vec::new(); labels(r.upcast_ref(), &mut l); l.join("") }).collect();
    if names != ["Harnesses", "Voice", "Desktop", "Advanced", "About"] {
        problems.push(format!("the Settings sidebar lists {names:?}"));
    }
    if buttons(&list) > 0 {
        problems.push("the Settings sidebar has buttons in its list".to_string());
    }
    let view = find(&world.card, "settings-view").unwrap();
    let shown = || { let mut l = Vec::new(); labels(&view, &mut l); l };
    if !shown_in(&view, &world.card) || shown().is_empty() {
        problems.push(format!("opening Settings shows {:?} in place of the conversation", shown()));
    }
    let leave = |sidebar: bool| {
        let page = find(&view, "settings-page").unwrap();
        let root = page.parent().unwrap().downgrade();
        let widgets: Vec<_> = shown_children(&page).iter().map(|group| group.downgrade()).collect();
        drop(page);
        if sidebar { show_listing(world, false); } else { rail[0].clone().downcast::<gtk::Button>().unwrap().emit_clicked(); }
        assert!(find(&view, "settings-page").is_none());
        let notify = glib::subclass::SignalId::lookup("notify", gtk::Window::static_type()).unwrap();
        assert!(!glib::signal::signal_has_handler_pending(&world._window, notify, Some(glib::Quark::from_str("is-active")), true));
        wait_for(|| root.upgrade().is_none() && widgets.iter().all(|w| w.upgrade().is_none()), "Settings component and groups freed");
        if sidebar { show_listing(world, true); } else { rail[5].clone().downcast::<gtk::Button>().unwrap().emit_clicked(); }
    };
    for (row, expected) in rows.iter().zip([
        &["Harnesses", "Model", "Effort"][..],
        &["Voice", "Microphone", "Speaker", "Speaking voice"],
        &["Start on login", "Voice shortcut"],
        &["Skills directory", "Agent timeout (seconds)"],
        &["About", "Copy version", concat!("Saambha ", env!("CARGO_PKG_VERSION"))],
    ]) {
        if row.index() == 2 {
            list.downcast_ref::<gtk::ListBox>().unwrap().select_row(Some(row));
        } else {
            row.emit_activate();
        }
        // Leave before the main loop can deliver any page loads.
        leave(false);
        wait_for(|| expected.iter().all(|name| shown().iter().any(|s| s == name)), "settings fields");
        if row.index() == 0 {
            check_picks(&view)?;
            if first_of::<gtk::Switch>(&view).is_some() || shown().iter().any(|s| matches!(s.as_str(), "Harness" | "Codex CLI" | "Claude Code" | "Antigravity CLI" | "Local model (Ollama)")) {
                problems.push(format!("Harnesses has a Harness label, per-harness rows or switches: {:?}", shown()));
            }
        }
        let title = names[row.index() as usize].as_str();
        if all(&view, "settings-title").len() != 1 || shown().iter().filter(|s| *s == title).count() != 1 {
            problems.push(format!("{title} doesn't show its one title once: {:?}", shown()));
        }
        if names[row.index() as usize] == "Advanced" {
            let entry = find(&view, "agent-timeout").unwrap().downcast::<gtk::Entry>().unwrap();
            let path = world._dir.path().join("preferences.json");
            let saved = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
            let skills = find(&view, "skills-dir").unwrap().downcast::<gtk::Entry>().unwrap();
            skills.grab_focus();
            skills.set_text("~/custom-skills");
            entry.grab_focus();
            if saved()["advanced"]["skills_dir"] != "~/custom-skills" { problems.push("leaving the Skills directory field did not save it".into()); }
            entry.set_text("901");
            entry.emit_activate();
            if saved()["advanced"]["agent_timeout"] != 901 { problems.push("timeout was not saved".into()); }
            entry.set_text("0");
            entry.emit_activate();
            if saved()["advanced"]["agent_timeout"] != 901 { problems.push("invalid timeout replaced saved value".into()); }
            if !shown().iter().any(|s| s.contains("whole number")) { problems.push("invalid timeout had no explanation".into()); }
        }
        if !row.is_selected() || !all(&view, "setup").is_empty() || shown().iter().any(|s| matches!(s.as_str(), "Save" | "Continue" | "Skip voice" | "Test connection")) {
            problems.push(format!("unexpected page for {expected:?}: {:?}", shown()));
        }
        for width in [theme::CONVERSATION_WIDTH, theme::CONVERSATION_WIDEST + theme::SIDEBAR_WIDTH] {
            view.size_allocate(&gtk::Allocation::new(0, 0, width, theme::PANEL_TALLEST), -1);
            let (offset, span) = saambha::ui::column::span(width);
            let left = (offset + theme::EDGE) as f32;
            let right = (offset + span - theme::EDGE) as f32;
            let page = find(&view, "settings-page").unwrap();
            let controls: Vec<_> = shown_children(&page).into_iter().flat_map(|group| shown_children(&group)).collect();
            if controls.len() < expected.len() { problems.push(format!("missing controls on {expected:?}")); }
            let mut bottom = 0.;
            for item in controls {
                let rect = bounds(&item, &view);
                if rect.y() < bottom + theme::SPACE_M as f32 {
                    problems.push(format!("{} on {expected:?} crowds the previous item", name(&item)));
                }
                bottom = rect.y() + rect.height();
                if (rect.x() - left).abs() > EPSILON || rect.x() + rect.width() > right + EPSILON {
                    problems.push(format!("{} on {expected:?} at {} outside {left}..{right}", name(&item), show(&rect)));
                }
            }
        }
        if title == "Advanced" {
            let entry = find(&view, "agent-timeout").unwrap().downcast::<gtk::Entry>().unwrap();
            entry.grab_focus();
            entry.set_text("902");
        }
        leave(true);
        if title == "Advanced" {
            assert_eq!(find(&view, "agent-timeout").unwrap().downcast::<gtk::Entry>().unwrap().text(), "902");
        }
    }
    show_listing(world, false);
    if shown_in(&view, &world.card) { problems.push("closing the sidebar left Settings open".into()); }
    show_listing(world, true);
    if !rows.last().unwrap().is_selected() || !shown().iter().any(|s| s == "Copy version") {
        problems.push("reopening Settings lost the last page".into());
    }
    rail[0].clone().downcast::<gtk::Button>().unwrap().emit_clicked();
    if shown_in(&view, &world.card) {
        problems.push("going back to Conversations still shows the Settings page".to_string());
    }
    for loading in [true, false] {
        rail[3].downcast_ref::<gtk::Button>().unwrap().emit_clicked();
        let page = find(&sidebar, "agents-section").unwrap();
        if loading {
            assert!(page.first_child().unwrap().next_sibling().is_none());
        } else {
            wait_for(|| shown_children(&page).len() > 1, "agents loaded");
        }
        let root = page.downgrade();
        drop(page);
        rail[0].downcast_ref::<gtk::Button>().unwrap().emit_clicked();
        assert!(find(&sidebar, "agents-section").is_none());
        wait_for(|| root.upgrade().is_none(), "Agents component freed");
    }
    show_listing(world, listed);
    world._window.set_visible(false);
    report(problems)
}

/// WIN-1: in its window the header is the title bar: what moves the window, at the top, with the
/// window's controls after Back to the card, in place of the card's close, laid out as in the card.
pub(super) fn in_the_window_the_header_is_its_title_bar(world: &World) -> Result<(), String> {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    world.panel.set_windowed(true);
    let (width, height) = world.laid_out.get();
    world.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
    let mut problems = Vec::new();
    let header = find(&world.card, "header").unwrap();
    if !header.parent().is_some_and(|handle| handle.is::<gtk::WindowHandle>() && world.card.first_child() == Some(handle)) {
        problems.push("the header isn't at the top of the card, moving the window".to_string());
    }
    let tips: Vec<String> = shown_children(&header).iter().filter_map(|item| item.tooltip_text()).map(Into::into).collect();
    let end = ["Back to the card", "Minimize", "Maximize", "Close the window"];
    if !tips.ends_with(&end.map(String::from)) {
        problems.push(format!("the header ends {tips:?}, not {end:?}"));
    }
    for check in [each_headers_items_share_its_centre_line, each_headers_items_are_evenly_spaced] {
        if let Err(why) = check(world) {
            problems.push(why);
        }
    }
    let glyphs: Vec<graphene::Rect> = shown_children(&header).iter().filter(|i| i.has_css_class("icon"))
        .map(|button| bounds(&button.first_child().unwrap(), &world.card)).collect();
    let (edge, card) = (theme::EDGE as f32, bounds(&world.card, &world.card));
    let last = glyphs.last().unwrap();
    for (what, at, on) in [("first", glyphs[0].x(), card.x() + (theme::SPACE_S + theme::ICON_PAD) as f32), ("last", last.x() + last.width(), card.x() + card.width() - edge)] {
        if (at - on).abs() > EPSILON {
            problems.push(format!("the header's {what} icon is at {at}, the window's edge at {on}"));
        }
    }
    world.panel.set_windowed(false);
    assert_eq!(world.card.first_child().as_ref(), Some(&header));
    for tip in ["Pop out", "Close"] { assert!(button(&header, tip).unwrap().get_visible()); }
    show_listing(world, listed);
    if find(&world.card, "header").unwrap().parent().as_ref() != Some(world.card.upcast_ref()) || button(&world.card, "Minimize").is_some_and(|b| b.get_visible()) {
        problems.push("back in the card, the header isn't the card's own, without the window's controls".to_string());
    }
    report(problems)
}
