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
mod components;
use components::*;
mod artifacts;
use artifacts::*;
mod widgets;
use widgets::*;
mod conversations;
use conversations::*;
mod growing;
use growing::*;
mod messages;
use messages::*;
mod hosts;
use hosts::*;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use axum::Json;
use gtk::prelude::*;
use gtk::{gdk, glib, graphene};
use saambha::compose;
use saambha::agent::harnesses::Role;
use saambha::agent::preferences::Pair;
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
    services: std::sync::Arc<saambha::services::Services>,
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
/// A check that makes a world of its own.
type LoneCheck = fn() -> Result<(), String>;

/// The exchanges in the long conversation.
const LONG: u32 = 200; // past the 3 pages of 30 the chat holds at a time

pub(super) fn run() -> std::process::ExitCode {
    gtk::init().expect("a display: where there's none, run under xvfb-run");
    theme::apply(&gdk::Display::default().expect("a display"));
    monitor_changes_are_seen_without_a_mapped_stage();
    stage_releases_its_surface_between_uses();
    dropdown_selection_is_gray();
    switching_during_read();
    let world = world();
    let checks: [(&str, Check); 62] = [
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
        ("the_smallest_window_keeps_the_conversations_width", the_smallest_window_keeps_the_conversations_width),
        ("the_models_pop_up_over_the_panel", the_models_pop_up_over_the_panel),
        ("the_header_names_the_conversation", the_header_names_the_conversation),
        ("hosts_are_saved_and_removed_in_the_header", hosts_are_saved_and_removed_in_the_header),
        ("live_draft_stays_visible", live_draft_stays_visible),
        ("stubs_show_as_skeletons_till_filled", stubs_show_as_skeletons_till_filled),
        ("a_live_ref_follows_its_file_while_shown", a_live_ref_follows_its_file_while_shown),
        ("updating_a_live_ref_keeps_the_scroll_and_focus", updating_a_live_ref_keeps_the_scroll_and_focus),
        ("removing_a_live_refs_focused_card_keeps_the_scroll", removing_a_live_refs_focused_card_keeps_the_scroll),
        ("a_live_refs_stack_becomes_a_grid_and_back_with_the_focus_kept", a_live_refs_stack_becomes_a_grid_and_back_with_the_focus_kept),
        ("a_slot_refilled_is_as_if_drawn_afresh", a_slot_refilled_is_as_if_drawn_afresh),
        ("markdown_tables_are_grids_that_change_in_place", markdown_tables_are_grids_that_change_in_place),
        ("what_is_typed_and_ticked_shows_and_reaches_actions", what_is_typed_and_ticked_shows_and_reaches_actions),
        ("long_intermediate_notes_wrap_inside_the_conversation", long_intermediate_notes_wrap_inside_the_conversation),
        ("live_activity_wraps_unbroken_text_and_can_be_selected", live_activity_wraps_unbroken_text_and_can_be_selected),
        ("selections_outlast_activity_updates", selections_outlast_activity_updates),
        ("a_note_grows_under_a_drag_either_way", a_note_grows_under_a_drag_either_way),
        ("a_command_shows_whole_on_hover_till_done_with", a_command_shows_whole_on_hover_till_done_with),
        ("the_steps_show_as_they_run_then_fold_away", the_steps_show_as_they_run_then_fold_away),
        ("thinking_indicator_shows_while_working_without_active_step", thinking_indicator_shows_while_working_without_active_step),
        ("running_conversations_are_marked_on_the_right", running_conversations_are_marked_on_the_right),
        ("stop_shows_only_in_the_commands_conversation", stop_shows_only_in_the_commands_conversation),
        ("watched_commands_show_with_per_watch_stop_without_main_stop", watched_commands_show_with_per_watch_stop_without_main_stop),
        ("activity_waits_for_conversation_switch", activity_waits_for_conversation_switch),
        ("send_stop_and_pause_are_one_size", send_stop_and_pause_are_one_size),
        ("messages_can_be_copied", messages_can_be_copied),
        ("a_messages_buttons_show_below_it", a_messages_buttons_show_below_it),
        ("a_messages_buttons_outlast_the_pointer_leaving", a_messages_buttons_outlast_the_pointer_leaving),
        ("one_line_messages_in_a_row_have_room_for_their_buttons", one_line_messages_in_a_row_have_room_for_their_buttons),
        ("a_messages_buttons_are_reached_by_keyboard", a_messages_buttons_are_reached_by_keyboard),
        ("messages_are_copied_and_used_again", messages_are_copied_and_used_again),
        ("a_waiting_message_has_its_own_buttons", a_waiting_message_has_its_own_buttons),
        ("the_auto_compact_mark_is_dragged_along_the_context_bar", the_auto_compact_mark_is_dragged_along_the_context_bar),
        ("a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up", a_long_conversation_opens_at_its_latest_and_the_rest_comes_as_its_scrolled_up),
        ("a_new_reply_after_many_steps_scrolls_to_the_end", a_new_reply_after_many_steps_scrolls_to_the_end),
        ("new_messages_append_in_place_and_scroll_to_the_end", new_messages_append_in_place_and_scroll_to_the_end),
        ("toast_overlay_shows_replaces_and_dismisses", toast_overlay_shows_replaces_and_dismisses),
        ("pin_and_unpin_conversations", pin_and_unpin_conversations),
        ("delete_conversation_with_undo_and_commit", delete_conversation_with_undo_and_commit),
        ("artifacts_are_listed_and_deleted_with_undo", artifacts_are_listed_and_deleted_with_undo),
        ("an_open_artifact_changes_in_place", an_open_artifact_changes_in_place),
        ("using_an_artifact_leaves_it_as_its_kept", using_an_artifact_leaves_it_as_its_kept),
        ("an_artifact_has_its_own_chats_beside_it", an_artifact_has_its_own_chats_beside_it),
        ("a_conversation_is_opened_in_an_artifact_from_its_rows_menu", a_conversation_is_opened_in_an_artifact_from_its_rows_menu),
        ("an_artifact_shows_its_data_as_it_comes", an_artifact_shows_its_data_as_it_comes),
        ("a_stream_runs_while_its_artifact_shows", a_stream_runs_while_its_artifact_shows),
        ("a_table_and_a_chart_change_in_place", a_table_and_a_chart_change_in_place),
        ("a_chart_fits_its_place", a_chart_fits_its_place),
        ("a_tick_stays_only_if_its_action_succeeds", a_tick_stays_only_if_its_action_succeeds),
        ("an_older_version_is_only_read_till_restored", an_older_version_is_only_read_till_restored),
        ("task_view_shows_linked_runs_and_opens_a_run_conversation", task_view_shows_linked_runs_and_opens_a_run_conversation),
        ("a_missing_harness_links_to_its_settings", a_missing_harness_links_to_its_settings),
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
    let alone: [(&str, LoneCheck); 11] = [
        ("a_scrolled_column_measures_only_its_height_at_a_width", a_scrolled_column_measures_only_its_height_at_a_width),
        ("a_long_waiting_message_stays_clear_of_the_live_steps", a_long_waiting_message_stays_clear_of_the_live_steps),
        ("a_rows_menu_pins_and_deletes_its_conversation", a_rows_menu_pins_and_deletes_its_conversation),
        ("a_conversation_is_branched_from_a_message", a_conversation_is_branched_from_a_message),
        ("conversations_are_searched_and_shown_by_category", conversations_are_searched_and_shown_by_category),
        ("sidebar_lists_fill_their_height_and_grow", sidebar_lists_fill_their_height_and_grow),
        ("pinned_conversations_lead_the_list", pinned_conversations_lead_the_list),
        ("a_conversations_subtasks_unfold_in_place", a_conversations_subtasks_unfold_in_place),
        ("a_tasks_runs_fill_the_view_and_grow", a_tasks_runs_fill_the_view_and_grow),
        ("a_rows_menu_is_built_when_opened", a_rows_menu_is_built_when_opened),
        ("another_host_is_shown_in_place", another_host_is_shown_in_place),
    ];
    for (name, check) in alone {
        match check() {
            Ok(()) => println!("ok     {name}"),
            Err(why) => {
                failed += 1;
                println!("FAILED {name}:\n{why}");
            }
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
    place(world);
    world.card.set_visible(true);
    allocate(world);
}

fn place(world: &World) {
    world.placed.set(world.panel.fit(1048));
}

fn allocate(world: &World) {
    // A gtk::Fixed (the stage) gives its child its natural size.
    let (_, width, _, _) = world.card.measure(gtk::Orientation::Horizontal, -1);
    let (_, height, _, _) = world.card.measure(gtk::Orientation::Vertical, width);
    world.card.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1);
    world.laid_out.set((width, height));
}

fn stage_releases_its_surface_between_uses() {
    use saambha::ui::overlay;

    let app = gtk::Application::builder().application_id("org.saambha.OverlayTest").build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let disc = gtk::DrawingArea::new();
    let painted = Rc::new(std::cell::Cell::new(false));
    disc.set_draw_func(glib::clone!(#[strong] painted, move |_, _, _, _| painted.set(true)));
    let fixed = gtk::Fixed::new();
    let card = gtk::Box::default();
    card.append(&gtk::Button::with_label("Card"));
    fixed.put(&card, 0.0, 0.0);
    let (stage, dot) = overlay::windows(&app, &fixed, &disc);
    overlay::keyboard_on_click(&stage, move || Some(card.clone()));
    let mut output = overlay::Output::default();
    assert!(output.changed(&stage).is_some());
    assert!(output.changed(&stage).is_none(), "unchanged work area triggered reflow");
    dot.set_visible(true);
    wait_for(|| painted.get(), "dot paint");
    for _ in 0..2 {
        painted.set(false);
        stage.set_visible(true);
        wait_for(|| stage.is_mapped(), "stage mapping");
        let surface = stage.surface().unwrap();
        assert_transparent_before_paint(&surface);
        wait_for(|| stage.pick(20.0, 16.0, gtk::PickFlags::DEFAULT).is_some_and(|w| w.is_ancestor(&fixed)), "card layout");
        keyboard_on_click_not_reflow(&stage);
        overlay::put_away(&stage, &disc);
        assert!(surface.is_destroyed());
        let windows = gtk::Window::toplevels();
        assert_eq!(windows.item(windows.n_items() - 1).and_downcast::<gtk::Window>(), Some(dot.clone()));
        assert!(!stage.is_mapped());
        assert!(dot.is_mapped());
        overlay::place_dot(&dot, &stage, [0; 4]);
        overlay::release_input(&stage);
        if saambha::ui::x11::is_x11(&stage) {
            wait_for(|| painted.get(), "dot paint to release the shared buffer");
        }
    }
    stage.destroy();
    dot.destroy();
}

/// Read synchronously after mapping, before the main loop can draw GTK's first frame.
fn assert_transparent_before_paint(surface: &gdk::Surface) {
    use gdk4_x11::{X11Display, X11Surface, x11::xlib};

    let Some(window) = surface.downcast_ref::<X11Surface>() else { return };
    let display = surface.display().downcast::<X11Display>().unwrap();
    let x = xlib::Xlib::open().unwrap();
    // SAFETY: the mapped window and display are live. Read one row inside the window,
    // then release the image returned by Xlib.
    unsafe {
        let mut attrs = std::mem::MaybeUninit::uninit();
        assert_ne!((x.XGetWindowAttributes)(display.xdisplay(), window.xid(), attrs.as_mut_ptr()), 0);
        let attrs = attrs.assume_init();
        let row = (x.XGetImage)(display.xdisplay(), window.xid(), 0, attrs.height / 2,
                                attrs.width as u32, 1, !0, xlib::ZPixmap);
        assert!(!row.is_null());
        let opaque = (0..attrs.width).filter(|&i| (x.XGetPixel)(row, i, 0) >> 24 != 0).count();
        (x.XDestroyImage)(row);
        assert_eq!(opaque, 0, "stage flashed before its first frame");
    }
}

fn monitor_changes_are_seen_without_a_mapped_stage() {
    let monitor = gdk::Display::default().unwrap().monitors().item(0).and_downcast::<gdk::Monitor>().unwrap();
    let outputs = gtk::gio::ListStore::new::<gdk::Monitor>();
    outputs.append(&monitor);
    let changes = Rc::new(Cell::new(0));
    saambha::ui::overlay::watch_monitors(outputs.upcast_ref(), glib::clone!(#[strong] changes, move || {
        changes.set(changes.get() + 1);
    }));
    monitor.notify("geometry");
    assert_eq!(changes.get(), 1);
    outputs.remove(0);
    monitor.notify("geometry");
    assert_eq!(changes.get(), 2);
    outputs.append(&monitor);
    assert_eq!(changes.get(), 3);
    monitor.notify("geometry");
    assert_eq!(changes.get(), 4);
}

fn keyboard_on_click_not_reflow(stage: &gtk::Window) {
    use gdk4_x11::{X11Display, X11Surface, x11::xlib};
    use saambha::ui::{layout::Rect, overlay, x11};

    let Some(window) = stage.surface().and_downcast::<X11Surface>() else { return };
    let display = window.display().downcast::<X11Display>().unwrap();
    let x = xlib::Xlib::open().unwrap();
    x11::set_accept_focus(stage, false);
    overlay::set_card(stage, Some(Rect { x: 10, y: 10, width: 200, height: 100 }));
    // SAFETY: the stage is mapped; Xlib allocates the hints and we free them after reading.
    let accepts_focus = || unsafe {
        let hints = (x.XGetWMHints)(display.xdisplay(), window.xid());
        assert!(!hints.is_null());
        let accepts = (*hints).input;
        (x.XFree)(hints.cast());
        accepts
    };
    assert_eq!(accepts_focus(), xlib::False);
    let click = stage.observe_controllers().iter::<glib::Object>().flatten()
        .filter_map(|c| c.downcast::<gtk::GestureClick>().ok())
        .find(|c| c.button() == 0 && c.propagation_phase() == gtk::PropagationPhase::Capture).unwrap();
    click.emit_by_name::<()>("pressed", &[&1i32, &20.0f64, &16.0f64]);
    assert_eq!(accepts_focus(), xlib::True);
}
