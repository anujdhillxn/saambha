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

/// CHAT-11, AGENT-4: the same controls in the conversation menu and Settings → Harnesses & models.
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
    if names != ["Conversations", "Tasks", "Artifacts", "Logs", "Settings"] {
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
        ("Artifacts again", &buttons[2], section(2, "Artifacts")),
        ("the header's toggle", &header_toggle, (false, None, vec![])),
        ("the header's toggle again", &header_toggle, section(2, "Artifacts")),
        ("Logs", &buttons[3], section(2, "Artifacts")),
        ("Settings", &buttons[4], section(4, "Settings")),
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

/// CHAT-21 through CHAT-23, AGENT-6, AGENT-7: the pages replace the conversation, with their controls on its left edge.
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
    rail[4].clone().downcast::<gtk::Button>().unwrap().emit_clicked();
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
    if names != ["Harnesses & models", "Agents", "Voice", "Desktop", "Advanced", "About"] {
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
        if sidebar { show_listing(world, true); } else { rail[4].clone().downcast::<gtk::Button>().unwrap().emit_clicked(); }
    };
    for (row, expected) in rows.iter().zip([
        &["Harnesses & models", "Model", "Default for new chats", "Writes chat titles", "Default for scheduled tasks", "Default effort",
          "Auto-compact threshold", "Show in chat picker"][..],
        &["Agents", "ui-agent", "Lays out panels", "Harness: claude", "Writes: src", "Memory: 2G"],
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
            if shown().iter().any(|s| matches!(s.as_str(), "Harness" | "Codex CLI" | "Claude Code" | "Antigravity CLI" | "Local model (Ollama)")) {
                problems.push(format!("Harnesses has a Harness label, per-harness rows: {:?}", shown()));
            }
            if let Err(why) = a_models_properties_are_saved_as_theyre_changed(world, &view) { problems.push(why); }
        }
        let title = names[row.index() as usize].as_str();
        if all(&view, "settings-title").len() != 1 || shown().iter().filter(|s| *s == title).count() != 1 {
            problems.push(format!("{title} doesn't show its one title once: {:?}", shown()));
        }
        if title == "Agents" {
            let path = world._dir.path().join(AGENT_MD);
            let given = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, given.replace("2G", "3G")).unwrap();
            leave(false);
            wait_for(|| shown().iter().any(|s| s == "Memory: 3G"), "AGENT.md read again as Agents opens again");
            std::fs::write(&path, given).unwrap();
        }
        if title == "Advanced" {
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
    show_listing(world, listed);
    world._window.set_visible(false);
    report(problems)
}

/// SETUP-9: a command its harness isn't there to run links to *Harnesses & models*, whichever page was shown last.
pub(super) fn a_missing_harness_links_to_its_settings(world: &World) -> Result<(), String> {
    world._window.present();
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let shown = || { world.panel.show(None); wait_for(|| world.panel.settled(), "the panel to show"); };
    let open = world.services.open.shown().unwrap();
    world.services.new_conversation();
    world.services.harnesses.switch_harness("claude", None); // not installed here
    shown();
    first_of::<gtk::TextView>(&main_widget(world)).unwrap().buffer().set_text("hello");
    button(&world.card, "Send").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    wait_for(|| world.panel.toast_visible(), "the link to Settings");
    let link = find(&world.card, "toast-action").unwrap().downcast::<gtk::Button>().unwrap();
    let mut problems = Vec::new();
    if link.label().as_deref() != Some("Settings → Harnesses & models") { problems.push(format!("the link says {:?}", link.label())); }
    link.emit_clicked();
    let title = || find(&find(&world.card, "settings-view").unwrap(), "settings-title").and_downcast::<gtk::Label>().map(|t| t.label().to_string());
    let row = first_of::<gtk::ListBoxRow>(&find(&world.card, "settings-list").unwrap()).unwrap();
    if title().as_deref() != Some("Harnesses & models") || !row.is_selected() {
        problems.push(format!("the link opens {:?}, its row selected: {}", title(), row.is_selected()));
    }
    let started = world.services.open.shown().unwrap();
    shown_children(&find(&world.card, "rail").unwrap())[0].clone().downcast::<gtk::Button>().unwrap().emit_clicked();
    world.services.delete_conversation(&started).unwrap();
    world.services.resume(&open);
    shown();
    show_listing(world, listed);
    world._window.set_visible(false);
    report(problems)
}

/// AGENT-4, AGENT-5, MODEL-1 to MODEL-4: on *Harnesses & models*, looking at a model changes nothing, and
/// what's changed is saved for it alone.
fn a_models_properties_are_saved_as_theyre_changed(world: &World, view: &gtk::Widget) -> Result<(), String> {
    fn every<W: IsA<gtk::Widget>>(widget: &gtk::Widget, found: &mut Vec<W>) {
        if let Ok(item) = widget.clone().downcast::<W>() { found.push(item); }
        let mut child = widget.first_child();
        while let Some(c) = child { every(&c, found); child = c.next_sibling(); }
    }
    let switches = || { let mut found: Vec<gtk::Switch> = Vec::new(); every(view, &mut found); found };
    let entry = || first_of::<gtk::Entry>(view).unwrap();
    let notes = || all(view, "setting-note").into_iter().filter(|n| n.get_visible()).filter_map(|n| n.downcast::<gtk::Label>().ok()).map(|n| n.label().to_string()).collect::<Vec<_>>();
    let badges = |row: usize| all(&all(view, "choice")[row], "role").into_iter().map(|b| b.downcast::<gtk::Label>().unwrap().label().to_string()).collect::<Vec<_>>();
    let look_at = |row: usize| all(view, "choice")[row].clone().downcast::<gtk::ToggleButton>().unwrap().set_active(true);
    let path = world._dir.path().join("preferences.json");
    let saved = || std::fs::read_to_string(&path).ok();
    let harnesses = &world.services.harnesses;
    let pair = |model: &str| Pair { harness: "builtin".into(), model: model.into() };
    let (first, second) = (pair("gemma4:e4b"), pair("gemma4:12b-it-qat"));
    let mut problems = Vec::new();
    let mut check = |what: &str, right: bool| if !right { problems.push(format!("{what}: badges {:?} and {:?}, notes {:?}, saved {:?}", badges(0), badges(1), notes(), saved())) };

    let before = saved();
    check("the default is badged, its switch on and fixed", badges(0) == ["Default"] && switches()[0].is_active() && !switches()[0].is_sensitive());
    look_at(1);
    check("looking at a model changes nothing", saved() == before && badges(0) == ["Default"] && !switches()[0].is_active() && switches()[0].is_sensitive());

    for switch in &switches()[..3] { switch.set_active(true); }
    check("the roles move", badges(0).is_empty() && badges(1) == ["Default", "Titles", "Tasks"] && !switches()[0].is_sensitive());
    check("the roles are held", Role::ALL.iter().all(|role| harnesses.holder(*role).as_ref() == Some(&second)));
    for switch in &switches()[1..3] { switch.set_active(false); }
    check("the roles are given up", badges(1) == ["Default"] && harnesses.title_writer() == second && harnesses.holder(Role::Titles).is_none());

    first_of::<gtk::Scale>(view).unwrap().set_value(2.0);
    entry().set_text("40"); // saved as another model is looked at
    switches()[3].set_active(false);
    look_at(0);
    let set = harnesses.properties(&second);
    check("what's set is the model's", (set.effort.as_deref(), set.auto_compact, set.hidden) == (Some("medium"), Some(0.4), true));
    check("and no other's", harnesses.properties(&first) == Default::default() && entry().text().is_empty());

    look_at(1);
    check("it shows what's set", entry().text() == "40" && !switches()[3].is_active());
    for wrong in ["lots", "5"] {
        entry().set_text(wrong);
        entry().emit_activate();
        check("a wrong value is explained and not saved", harnesses.properties(&second) == set && notes().iter().any(|n| n.starts_with("Enter a whole number")));
    }
    entry().set_text("");
    entry().emit_activate();
    check("clearing the field unsets it", harnesses.properties(&second).auto_compact.is_none() && !notes().iter().any(|n| n.starts_with("Enter")));

    harnesses.update_properties(&second, |properties| *properties = Default::default());
    look_at(0);
    switches()[0].set_active(true);
    check("the default moves back", badges(0) == ["Default"] && badges(1).is_empty());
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
