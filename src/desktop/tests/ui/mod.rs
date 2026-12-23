mod fixture;
use fixture::*;
mod layout;
use layout::*;
mod controls;
use controls::*;
mod activity;
use activity::*;
mod chat;
use chat::*;
mod widgets;
use widgets::*;
mod conversations;
use conversations::*;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use axum::Json;
use gtk::prelude::*;
use gtk::{gdk, glib, graphene};
use saambha::compose;
use saambha::settings::Settings;
use saambha::status::{Activity, Step, Watching, Work};
use saambha::ui::panel::{Panel, ToastAction};
use saambha::ui::saved::Saved;
use saambha::ui::server::Server;
use saambha::ui::theme;
use serde_json::json;

/// Less than this apart is the same place: layouts land on whole pixels, glyph boxes on halves.
const EPSILON: f32 = 0.5;

struct World {
    panel: Rc<Panel>,
    card: gtk::Widget,
    /// The size its placement assumes, and the size it's laid out at.
    placed: Cell<(i32, i32)>,
    laid_out: Cell<(i32, i32)>,
    /// What it shows as going on.
    busy: Activity,
    _window: gtk::Window,
    _runtime: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

type Check = fn(&World) -> Result<(), String>;

/// The exchanges in the long conversation.
const LONG: u32 = 200; // past the 3 pages of 30 the chat holds at a time

pub(super) fn run() -> std::process::ExitCode {
    gtk::init().expect("a display: where there's none, run under xvfb-run");
    theme::apply(&gdk::Display::default().expect("a display"));
    dropdown_selection_is_gray();
    let world = world();
    let checks: [(&str, Check); 28] = [
        ("the_conversation_keeps_its_width", the_conversation_keeps_its_width),
        ("the_panel_is_the_size_its_placement_assumes", the_panel_is_the_size_its_placement_assumes),
        ("nothing_overlaps_pokes_out_or_is_cut_off", nothing_overlaps_pokes_out_or_is_cut_off),
        ("each_headers_items_share_its_centre_line", each_headers_items_share_its_centre_line),
        ("each_headers_items_are_evenly_spaced", each_headers_items_are_evenly_spaced),
        ("content_starts_on_the_edge", content_starts_on_the_edge),
        ("the_header_spans_the_card_above_the_sidebar_and_conversation", the_header_spans_the_card_above_the_sidebar_and_conversation),
        ("the_rail_picks_the_sidebars_section", the_rail_picks_the_sidebars_section),
        ("settings_lists_its_pages_and_shows_the_picked_one", settings_lists_its_pages_and_shows_the_picked_one),
        ("in_the_window_the_header_is_its_title_bar", in_the_window_the_header_is_its_title_bar),
        ("the_models_pop_up_over_the_panel", the_models_pop_up_over_the_panel),
        ("the_header_names_the_conversation", the_header_names_the_conversation),
        ("the_steps_show_as_they_run_then_fold_away", the_steps_show_as_they_run_then_fold_away),
        ("thinking_indicator_shows_while_working_without_active_step", thinking_indicator_shows_while_working_without_active_step),
        ("running_conversations_are_marked_on_the_right", running_conversations_are_marked_on_the_right),
        ("stop_shows_only_in_the_commands_conversation", stop_shows_only_in_the_commands_conversation),
        ("watched_commands_show_with_per_watch_stop_without_main_stop", watched_commands_show_with_per_watch_stop_without_main_stop),
        ("activity_waits_for_conversation_switch", activity_waits_for_conversation_switch),
        ("send_stop_and_pause_are_one_size", send_stop_and_pause_are_one_size),
        ("messages_can_be_copied", messages_can_be_copied),
        ("the_auto_compact_mark_is_dragged_along_the_context_bar", the_auto_compact_mark_is_dragged_along_the_context_bar),
        ("a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up", a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up),
        ("a_new_reply_after_many_steps_scrolls_to_the_end", a_new_reply_after_many_steps_scrolls_to_the_end),
        ("new_messages_append_in_place_and_scroll_to_the_end", new_messages_append_in_place_and_scroll_to_the_end),
        ("toast_overlay_shows_replaces_and_dismisses", toast_overlay_shows_replaces_and_dismisses),
        ("pin_and_unpin_conversations", pin_and_unpin_conversations),
        ("delete_conversation_with_undo_and_commit", delete_conversation_with_undo_and_commit),
        ("task_view_shows_linked_runs_and_opens_a_run_conversation", task_view_shows_linked_runs_and_opens_a_run_conversation),
    ];
    let mut failed = 0;
    for (name, check) in checks {
        // Each in the panel's two widths: with the conversations listed and without.
        for listed in [true, false] {
            show_listing(&world, listed);
            match check(&world) {
                Ok(()) => println!("ok     {name} (conversations {})", if listed { "listed" } else { "put away" }),
                Err(why) => {
                    failed += 1;
                    println!("FAILED {name} (conversations {}):\n{why}", if listed { "listed" } else { "put away" });
                }
            }
        }
    }
    match a_rows_menu_pins_and_deletes_its_conversation() {
        Ok(()) => println!("ok     a_rows_menu_pins_and_deletes_its_conversation"),
        Err(why) => {
            failed += 1;
            println!("FAILED a_rows_menu_pins_and_deletes_its_conversation:\n{why}");
        }
    }
    // COST-5: close before the queued command even starts, so it cannot have finished.
    let input = first_of::<gtk::TextView>(&main_widget(&world)).unwrap();
    input.buffer().set_text("hello");
    button(&world.card, "Send").and_downcast::<gtk::Button>().unwrap().emit_clicked();
    assert_eq!(input.buffer().char_count(), 0);
    let panel = Rc::downgrade(&world.panel);
    drop(world.panel);
    assert!(panel.upgrade().is_none(), "the queued command retained the panel");
    println!("\nui: {failed} failed");
    std::process::ExitCode::from(u8::from(failed > 0))
}

/// Runs the main loop until [done], at most a few seconds.
fn wait_for(done: impl Fn() -> bool, what: &str) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "{what} never came");
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Scrolls the chat up till all its exchanges are built.
fn scroll_to_the_top(world: &World) {
    let listed = find(&world.card, "sidebar").unwrap().get_visible();
    let adjustment = find(&main_widget(world), "chat").unwrap().ancestor(gtk::ScrolledWindow::static_type()).unwrap()
        .downcast::<gtk::ScrolledWindow>().unwrap().vadjustment();
    loop {
        let rows = shown_children(&find(&main_widget(world), "chat").unwrap()).len();
        adjustment.set_value(adjustment.lower() + 1.0); // off the top, so going to it reaches it again
        adjustment.set_value(adjustment.lower());
        while glib::MainContext::default().iteration(false) {}
        show_listing(world, listed);
        if shown_children(&find(&main_widget(world), "chat").unwrap()).len() == rows {
            break;
        }
    }
}

/// Puts the conversations list away or brings it back, as its button does, and lays the panel out as
/// the stage does: at the size its placement asks for, measured while it's still put away.
fn show_listing(world: &World, listed: bool) {
    let toggle = find(&world.card, "header").and_then(|bar| bar.first_child()).filter(|b| b.has_css_class("icon")).unwrap();
    if find(&world.card, "sidebar").unwrap().get_visible() != listed {
        toggle.downcast::<gtk::Button>().unwrap().emit_clicked();
    }
    world.card.set_visible(false);
    world.placed.set(world.panel.fit(1048));
    world.card.set_visible(true);
    // A gtk::Fixed (the stage) gives its child its natural size.
    let (_, width, _, _) = world.card.measure(gtk::Orientation::Horizontal, -1);
    let (_, height, _, _) = world.card.measure(gtk::Orientation::Vertical, width);
    world.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
    world.laid_out.set((width, height));
}
