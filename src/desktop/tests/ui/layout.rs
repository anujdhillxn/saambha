use super::*;

pub(super) fn the_panel_is_the_size_its_placement_assumes(world: &World) -> Result<(), String> {
    let ((width, height), (actual_width, actual_height)) = (world.placed.get(), world.laid_out.get());
    if (actual_width, actual_height) != (width, height) {
        return Err(format!("  placed as {width}x{height}, but laid out {actual_width}x{actual_height}"));
    }
    Ok(())
}

pub(super) fn nothing_overlaps_pokes_out_or_is_cut_off(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    walk(&world.card, &world.card, &mut problems);
    report(problems)
}

pub(super) fn each_headers_items_share_its_centre_line(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    for bar in all(&world.card, "bar") {
        let bar_box = bounds(&bar, &world.card);
        let middle = bar_box.y() + bar_box.height() / 2.0;
        for item in shown_children(&bar) {
            let item_box = bounds(&item, &world.card);
            let centre = item_box.y() + item_box.height() / 2.0;
            if (centre - middle).abs() > EPSILON {
                problems.push(format!("{} is centred at {centre}, its header at {middle}", name(&item)));
            }
        }
    }
    report(problems)
}

pub(super) fn each_headers_items_are_evenly_spaced(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let gap = 2.0 * theme::ICON_PAD as f32;
    for bar in all(&world.card, "bar") {
        let items: Vec<(String, graphene::Rect)> = shown_children(&bar).iter().map(|item| (name(item), drawn(item, &world.card))).collect();
        for pair in items.windows(2) {
            let ((a, a_box), (b, b_box)) = (&pair[0], &pair[1]);
            let apart = b_box.x() - (a_box.x() + a_box.width());
            if (apart - gap).abs() > EPSILON {
                problems.push(format!("{a} and {b} are {apart} apart, not {gap}"));
            }
        }
    }
    report(problems)
}

pub(super) fn content_starts_on_the_edge(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let edge = theme::EDGE as f32;
    let main = main_side(world);
    let (left, right) = (main.x() + edge, main.x() + main.width() - edge);
    let header = find(&world.card, "header").unwrap();
    let glyphs: Vec<graphene::Rect> = shown_children(&header).iter().filter(|i| i.has_css_class("icon"))
        .map(|button| bounds(&button.first_child().unwrap(), &world.card)).collect();
    let mut on = |what: &str, at: f32, edge: f32| {
        if (at - edge).abs() > EPSILON {
            problems.push(format!("{what} is at {at}, the edge at {edge}"));
        }
    };
    // the header spans the card (CHAT-6): its sidebar toggle aligns with the rail's icons, its last icon sits on the right edge
    let inside = inside_the_border(world);
    on("the header's first icon", glyphs.first().unwrap().x(), inside.x() + (theme::SPACE_S + theme::ICON_PAD) as f32);
    on("the header's last icon", glyphs.last().unwrap().x() + glyphs.last().unwrap().width(), inside.x() + inside.width() - edge);
    for bubble in all(&world.card, "reply").into_iter().chain(all(&world.card, "when").into_iter().filter(|w| w.parent().is_some_and(|p| p.has_css_class("chat")))) {
        on(&format!("{} (from the left)", name(&bubble)), bounds(&bubble, &world.card).x(), left);
    }
    for bubble in all(&world.card, "said").into_iter().filter(|b| shown_in(b, &world.card)) {
        let at = bounds(&bubble, &world.card);
        on(&format!("{} (from the right)", name(&bubble)), at.x() + at.width(), right);
    }
    let entry = bounds(&find(&world.card, "field").unwrap(), &world.card);
    on("the text box", entry.x(), left);
    let last = all(&world.card, "action").into_iter().filter(|b| shown_in(b, &world.card)).last().unwrap();
    let last = bounds(&last, &world.card);
    on("the last of Send, Stop and Pause", last.x() + last.width(), right);
    let meta = bounds(&find(&world.card, "meta").unwrap().parent().unwrap(), &world.card);
    on("the context count and model", meta.x() + meta.width(), right);
    if let Some(sidebar) = find(&world.card, "sidebar").filter(|s| s.get_visible()) {
        let side = bounds(&sidebar, &world.card);
        let title = bounds(&all(&sidebar, "sidebar-title").into_iter().find(|t| shown_in(t, &sidebar)).unwrap(), &world.card);
        on("the conversations' title", title.x(), side.x() + edge);
        let names = first_of::<gtk::ListBox>(&sidebar).unwrap();
        for this in (0..).map_while(|at| names.row_at_index(at)) {
            let this: gtk::Widget = this.upcast();
            let label = first_of::<gtk::Label>(&this).unwrap();
            // a subtask nested under the conversation that started it
            let nest = if find(&this, "nested").is_some() { theme::NEST as f32 } else { 0.0 };
            on(&format!("the conversation {:?}", label.label()), bounds(&label, &world.card).x(), side.x() + edge + nest);
        }
    }
    report(problems)
}

pub(super) fn the_conversation_keeps_its_width(world: &World) -> Result<(), String> {
    let mut problems = Vec::new();
    let card = bounds(&world.card, &world.card);
    let sidebar = find(&world.card, "sidebar").filter(|s| s.get_visible()).map_or(0.0, |s| bounds(&s, &world.card).width());
    let rail = bounds(&find(&world.card, "rail").unwrap(), &world.card).width();
    let conversation = card.width() - rail - sidebar;
    if (rail - theme::RAIL_WIDTH as f32).abs() > EPSILON {
        problems.push(format!("the rail is {rail} wide, not {}", theme::RAIL_WIDTH));
    }
    if sidebar > 0.0 && (sidebar - theme::SIDEBAR_WIDTH as f32).abs() > EPSILON {
        problems.push(format!("the sidebar is {sidebar} wide, not {}", theme::SIDEBAR_WIDTH));
    }
    if (conversation - theme::CONVERSATION_WIDTH as f32).abs() > EPSILON {
        problems.push(format!("the conversation is {conversation} wide, not {}", theme::CONVERSATION_WIDTH));
    }
    report(problems)
}

pub(super) fn the_header_spans_the_card_above_the_sidebar_and_conversation(world: &World) -> Result<(), String> {
    // CHAT-6: the header spans the card on top, the sidebar and the conversation below it
    let mut problems = Vec::new();
    let card = inside_the_border(world);
    let header_widget = find(&world.card, "header").unwrap();
    let header = bounds(&header_widget, &world.card);
    if (header.height() - theme::BAR as f32).abs() > EPSILON {
        problems.push(format!("the header is {} tall, not {}", header.height(), theme::BAR));
    }
    if (header.x() - card.x()).abs() > EPSILON || (header.width() - card.width()).abs() > EPSILON || (header.y() - card.y()).abs() > EPSILON {
        problems.push(format!("the header is at {}, {} wide, not across the card's top, {} wide", header.x(), header.width(), card.width()));
    }
    let below = header.y() + header.height() + theme::HAIRLINE as f32; // the hairline between
    // CHAT-10: the rail on the card's left, then the sidebar
    let rail_widget = find(&world.card, "rail").unwrap();
    let rail = bounds(&rail_widget, &world.card);
    if (rail.x() - card.x()).abs() > EPSILON {
        problems.push(format!("the rail starts at {}, not the card's left", rail.x()));
    }
    // CHAT-6, CHAT-10: the sidebar toggle aligns horizontally with the rail's buttons and has the same vertical gap to Conversations as between consecutive rail buttons
    let toggle = bounds(&header_widget.first_child().unwrap(), &world.card);
    let rail_buttons: Vec<graphene::Rect> = shown_children(&rail_widget).iter().map(|b| bounds(b, &world.card)).collect();
    let toggle_cx = toggle.x() + toggle.width() / 2.0;
    for (i, button) in rail_buttons.iter().enumerate() {
        let cx = button.x() + button.width() / 2.0;
        if (cx - toggle_cx).abs() > EPSILON {
            problems.push(format!("rail button {i} is centred at x {cx}, the sidebar toggle at {toggle_cx}"));
        }
    }
    let toggle_gap = rail_buttons[0].y() - (toggle.y() + toggle.height());
    if (toggle_gap - theme::RAIL_GAP as f32).abs() > EPSILON {
        problems.push(format!("gap from sidebar toggle to Conversations is {toggle_gap}, not {}", theme::RAIL_GAP));
    }
    for (i, pair) in rail_buttons[..3].windows(2).enumerate() {
        let gap = pair[1].y() - (pair[0].y() + pair[0].height());
        if (gap - toggle_gap).abs() > EPSILON {
            problems.push(format!("gap between rail buttons {i} and {} is {gap}, not {toggle_gap}", i + 1));
        }
    }
    let (logs, gear) = (rail_buttons[3], rail_buttons[4]);
    let gap = gear.y() - (logs.y() + logs.height());
    if (gap - toggle_gap).abs() > EPSILON {
        problems.push(format!("gap between Logs and Settings is {gap}, not {toggle_gap}"));
    }
    let mut sides = vec![("the conversation", main_side(world)), ("the rail", rail)];
    let sidebar = find(&world.card, "sidebar").unwrap();
    if sidebar.get_visible() {
        let side = bounds(&sidebar, &world.card);
        if (side.x() - (rail.x() + rail.width())).abs() > EPSILON {
            problems.push(format!("the sidebar starts at {}, not right after the rail", side.x()));
        }
        sides.push(("the sidebar", side));
    }
    for (what, side) in sides {
        if (side.y() - below).abs() > EPSILON {
            problems.push(format!("{what} starts at {}, not right below the header at {below}", side.y()));
        }
    }
    report(problems)
}

/// WIN-5: however small the window is made, the conversation is never narrower than in the card.
pub(super) fn the_smallest_window_keeps_the_conversations_width(world: &World) -> Result<(), String> {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let chat = || bounds(&find(&main_widget(world), "chat").unwrap(), &world.card).width();
    let in_card = chat();
    world.panel.set_windowed(true);
    let (width, ..) = world.card.measure(gtk::Orientation::Horizontal, -1);
    let (height, ..) = world.card.measure(gtk::Orientation::Vertical, width);
    world.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
    let in_window = chat();
    world.panel.set_windowed(false);
    show_listing(world, listed);
    if in_window + EPSILON < in_card {
        return Err(format!("  the conversation is {in_window} wide in the smallest window, {in_card} in the card"));
    }
    Ok(())
}

/// COST-6: sizes never shown don't lay out what a scroller holds.
pub(super) fn a_scrolled_column_measures_only_its_height_at_a_width() -> Result<(), String> {
    use gtk::Orientation::{Horizontal, Vertical};
    use saambha::ui::column::Column;

    let text = gtk::Label::builder().label("some words to wrap ".repeat(100)).wrap(true).build();
    let column = Column::scrolled(&text);
    let size = |orientation, for_size| { let (minimum, natural, ..) = column.measure(orientation, for_size); (minimum, natural) };
    let narrowest = theme::CONVERSATION_NARROWEST;
    assert_eq!(size(Horizontal, -1), (narrowest, narrowest));
    assert_eq!(size(Vertical, -1), (0, 0));
    for (width, inner) in [(narrowest, narrowest), (theme::CONVERSATION_WIDEST + 300, theme::CONVERSATION_WIDEST)] {
        let (minimum, natural, ..) = text.measure(Vertical, inner);
        assert_eq!(size(Vertical, width), (minimum, natural));
    }
    Ok(())
}
