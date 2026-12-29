use gtk::glib::translate::IntoGlib;
use saambha::runs::{Message, Run};
use saambha::status::Waiting;

use super::*;
use super::conversations::labels_in;

const CONVERSATION: &str = "current";

/// The conversation's scrolled window's holder: what's in view of it, with the buttons over it.
fn pane(world: &World) -> gtk::Widget {
    find(&main_widget(world), "chat").unwrap().ancestor(gtk::ScrolledWindow::static_type()).unwrap().parent().unwrap()
}

fn controller<C: IsA<glib::Object>>(widget: &gtk::Widget) -> C {
    let controllers = widget.observe_controllers();
    (0..controllers.n_items()).find_map(|i| controllers.item(i).and_downcast::<C>()).unwrap()
}

fn move_to(world: &World, x: f32, y: f32) {
    let motion: gtk::EventControllerMotion = controller(&pane(world));
    motion.emit_by_name::<()>("motion", &[&f64::from(x), &f64::from(y)]);
}

fn point(world: &World, x: f32, y: f32) {
    move_to(world, x, y);
    laid_out();
}

fn move_out(world: &World) {
    let motion: gtk::EventControllerMotion = controller(&pane(world));
    motion.emit_by_name::<()>("leave", &[]);
}

fn leave(world: &World) {
    move_out(world);
    laid_out();
}

fn laid_out() {
    let start = Instant::now();
    wait_for(|| start.elapsed() > Duration::from_millis(80), "a few frames");
}

/// Where in the part of [widget] in view the pointer goes.
fn point_at(world: &World, widget: &gtk::Widget) {
    let pane = pane(world);
    let (at, view) = (bounds(widget, &pane), bounds(&pane, &pane));
    let seen = at.intersection(&view).expect("it's in view");
    point(world, seen.x() + seen.width() / 2.0, seen.y() + seen.height() / 2.0);
}

/// The bar of buttons, if it shows, and their names.
fn buttons(world: &World) -> Option<(gtk::Widget, Vec<String>)> {
    let bars: Vec<gtk::Widget> = all(&world.card, "message-bar");
    assert_eq!(bars.len(), 1, "one bar for every message");
    let bar = bars[0].clone();
    bar.get_visible().then(|| {
        let names = shown_children(&bar).iter().map(|b| b.tooltip_text().unwrap_or_default().to_string()).collect();
        (bar, names)
    })
}

fn press(world: &World, name: &str) {
    button(&find(&world.card, "message-bar").unwrap(), name).and_downcast::<gtk::Button>().unwrap_or_else(|| panic!("no {name}")).emit_clicked();
}

fn typed(world: &World) -> String {
    let buffer = first_of::<gtk::TextView>(&main_widget(world)).unwrap().buffer();
    buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
}

fn type_in(world: &World, text: &str) {
    first_of::<gtk::TextView>(&main_widget(world)).unwrap().buffer().set_text(text);
}

fn copied(world: &World) -> String {
    let text = Rc::new(std::cell::RefCell::new(None));
    world.card.clipboard().read_text_async(None::<&gtk::gio::Cancellable>, glib::clone!(#[strong] text, move |read| {
        text.replace(Some(read.ok().flatten().unwrap_or_default().to_string()));
    }));
    wait_for(|| text.borrow().is_some(), "the clipboard's text");
    text.take().unwrap()
}

/// Does [check] with the panel in a window on the display, so there's something to point at.
fn on_display(world: &World, check: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
    // The display's own pointer may be over the window, and enters it once it's mapped: only the one moved here counts.
    world.card.set_can_target(false);
    world._window.present();
    wait_for(|| world._window.is_mapped(), "the window to map");
    laid_out();
    let mut problems = Vec::new();
    check(&mut problems);
    leave(world);
    type_in(world, "");
    world.panel.show(Some(&world.busy));
    settle(world);
    world._window.set_visible(false);
    world.card.set_can_target(true);
    report(problems)
}

/// CHAT-37: the buttons go once the pointer has left them, not while GTK handles it leaving: it crashes going on up
/// from the one it left if that's out of the bar by then.
pub(super) fn a_messages_buttons_outlast_the_pointer_leaving(world: &World) -> Result<(), String> {
    on_display(world, |problems| {
        let chat = find(&main_widget(world), "chat").unwrap();
        let reply = shown_children(&chat).into_iter().rfind(|row| row.has_css_class("reply")).expect("a reply");
        let view = chat.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap();
        view.vadjustment().set_value(f64::from(bounds(&reply, &chat).y()));
        laid_out();
        point_at(world, &reply);
        let (bar, _) = buttons(world).expect("the reply's buttons");
        let left = bar.first_child().unwrap();
        move_out(world);
        if left.parent().as_ref() != Some(&bar) {
            problems.push("the button left is taken out while the pointer leaves it".into());
        }
        laid_out();
        if buttons(world).is_some() {
            problems.push("the buttons stay with the pointer gone".into());
        }
    })
}

/// CHAT-37: a bar of buttons shows right below the message pointed at, at the right end of the user's and the
/// left end of a reply, out of view if that is, and moves nothing.
pub(super) fn a_messages_buttons_show_below_it(world: &World) -> Result<(), String> {
    on_display(world, |problems| {
        let (pane, chat) = (pane(world), find(&main_widget(world), "chat").unwrap());
        let adjustment = chat.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap().vadjustment();
        let view = bounds(&pane, &pane);
        let mut pointed = 0;
        let to = |value: f64| {
            adjustment.set_value(value);
            laid_out();
        };
        let mut check = |message: &gtk::Widget, reply: bool| {
            leave(world);
            // Down the chat, its bottom edge in view, then its middle, then its top.
            let at = bounds(message, &chat);
            let page = view.height();
            for value in [at.y() + at.height() - page / 2.0, at.y() + at.height() / 2.0 - page / 2.0, at.y() - page / 2.0] {
                to(f64::from(value));
                let rows = |chat: &gtk::Widget| shown_children(chat).iter().map(|row| show(&bounds(row, &pane))).collect::<Vec<_>>();
                let before = rows(&chat);
                if buttons(world).is_some() {
                    problems.push(format!("{} has buttons with nothing pointed at", name(message)));
                }
                point_at(world, message);
                let Some((bar, names)) = buttons(world) else {
                    problems.push(format!("{} has no buttons", name(message)));
                    continue;
                };
                pointed += 1;
                if names != if reply { vec!["Copy", "Branch from here"] } else { vec!["Copy", "Use again", "Branch from here"] } {
                    problems.push(format!("{} has {names:?}", name(message)));
                }
                let (on, bar) = (bounds(message, &pane), bounds(&bar, &pane));
                let top = on.y() + on.height();
                let left = if reply { on.x() } else { on.x() + on.width() - bar.width() };
                if (bar.y() - top).abs() > 1.0 || (bar.x() - left).abs() > 1.0 {
                    problems.push(format!("{} at {} has its buttons at {}, not {left},{top}", name(message), show(&on), show(&bar)));
                }
                if rows(&chat) != before {
                    problems.push(format!("the buttons of {} moved the chat", name(message)));
                }
                // On to the buttons themselves, if they're in view.
                if view.contains_point(&bar.center()) {
                    point(world, bar.center().x(), bar.center().y());
                }
                if buttons(world).map(|(_, now)| now) != Some(names) {
                    problems.push(format!("the buttons of {} went as they were pointed at", name(message)));
                }
                leave(world);
            }
        };
        for message in all(&chat, "said") {
            check(&message, false);
        }
        for message in all(&chat, "reply") {
            check(&message, true);
        }
        if pointed == 0 {
            problems.push("no message was pointed at".into());
        }
        // The steps shown live have none.
        to(adjustment.upper());
        point_at(world, &all(&chat, "steps").into_iter().rfind(|steps| steps.get_visible()).unwrap());
        if buttons(world).is_some() {
            problems.push("live activity has buttons".into());
        }
    })
}

/// CHAT-37: the chat keeps as much room below a message as its buttons take, so those of one-line messages in a
/// row, sent or waiting, cover none of the others, and stay as the pointer goes to them.
pub(super) fn one_line_messages_in_a_row_have_room_for_their_buttons(world: &World) -> Result<(), String> {
    on_display(world, |problems| {
        let db = rusqlite::Connection::open(world._dir.path().join("saambha.sqlite3")).unwrap();
        let before: i64 = db.query_row("SELECT max(id) FROM exchanges", [], |row| row.get(0)).unwrap();
        let details = json!({"type": "text", "text": "and shown"}).to_string();
        for (said, reply, details) in [("ok", "Said", details.as_str()), ("ok", "", ""), ("a somewhat longer one", "", ""), ("ok", "Done.", ""), ("ok", "Yes.", "")] {
            db.execute("INSERT INTO exchanges(conversation_id, asked_at, said, reply, details)
                        SELECT id, last_at + 1, ?1, ?2, ?3 FROM conversations WHERE session = ?4", (said, reply, details, CONVERSATION)).unwrap();
        }
        let runs = &world.services.runs;
        let _going = runs.start(CONVERSATION, true);
        let _waiting = ["yes", "a somewhat longer one", "no"].map(|said| {
            runs.start_with(CONVERSATION, true, true, Default::default(), Some(Message { said: said.into(), asked: said.into(), speak: false }))
        });
        world.panel.show(Some(&world.services.status.activity()));
        settle(world);
        world.panel.focus(); // to the end
        laid_out();
        let (pane, main) = (pane(world), main_widget(world));
        let mut messages: Vec<_> = [all(&main, "said"), all(&main, "reply")].concat().into_iter()
            .map(|message| (bounds(&message, &pane), message.has_css_class("reply"), message)).collect();
        messages.sort_by(|a, b| a.0.y().total_cmp(&b.0.y()));
        let row = messages.split_off(messages.len() - 9);
        let said = messages.last().unwrap();
        let shown = said.2.next_sibling().unwrap();
        let between = bounds(&shown, &pane).y() - said.0.y() - said.0.height();
        if (between - theme::SPACE_S as f32).abs() > EPSILON || shown.margin_bottom() == 0 {
            problems.push(format!("a reply's parts are {between} apart, with {} below it", shown.margin_bottom()));
        }
        for (i, (at, reply, message)) in row.iter().enumerate() {
            leave(world);
            point_at(world, message);
            let Some((bar, names)) = buttons(world) else {
                problems.push(format!("{} has no buttons", name(message)));
                continue;
            };
            let place = bounds(&bar, &pane);
            if (place.y() - at.y() - at.height()).abs() > EPSILON {
                problems.push(format!("{} at {} has its buttons at {}", name(message), show(at), show(&place)));
            }
            if let Some((next, ..)) = row.get(i + 1) && (next.y() - place.y() - place.height()).abs() > EPSILON {
                problems.push(format!("the buttons at {} don't fill the room above {}", show(&place), show(next)));
            }
            // From the end of the message away from them.
            let from = (if *reply { at.x() + at.width() - 1.0 } else { at.x() + 1.0 }, at.y() + 1.0);
            let to = place.center();
            for step in 0..=100 {
                let part = step as f32 / 100.0;
                move_to(world, from.0 + (to.x() - from.0) * part, from.1 + (to.y() - from.1) * part);
                if buttons(world).map(|(_, now)| now).as_ref() != Some(&names) || bounds(&bar, &pane) != place {
                    problems.push(format!("the buttons of {} went {step}% of the way to them", name(message)));
                    break;
                }
            }
        }
        db.execute("DELETE FROM exchanges WHERE id > ?1", [before]).unwrap();
    })
}

/// CHAT-37: the keyboard's focus in a message shows its buttons too, which Tab goes to, and past.
pub(super) fn a_messages_buttons_are_reached_by_keyboard(world: &World) -> Result<(), String> {
    on_display(world, |problems| {
        let said = all(&main_widget(world), "said");
        let keys: gtk::EventControllerKey = controller(&pane(world));
        let tab = |key: gdk::Key| keys.emit_by_name::<bool>("key-pressed", &[&key.into_glib(), &0u32, &gdk::ModifierType::empty()]);
        let focused = || gtk::prelude::GtkWindowExt::focus(&world._window).map(|widget| widget.tooltip_text().map_or_else(|| name(&widget), String::from)).unwrap_or_default();
        said[0].grab_focus();
        laid_out();
        if buttons(world).is_none() {
            problems.push("a focused message has no buttons".into());
        }
        // They scroll with it, out of view and back.
        let (pane, bar) = (pane(world), find(&world.card, "message-bar").unwrap());
        let adjustment = said[0].ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().unwrap().vadjustment();
        let start = adjustment.value();
        let half_out = start + f64::from(bounds(&bar, &pane).center().y());
        for value in [half_out, adjustment.upper(), start] {
            adjustment.set_value(value);
            laid_out();
            let (message, bar) = (bounds(&said[0], &pane), bounds(&bar, &pane));
            if (bar.y() - message.y() - message.height()).abs() > EPSILON {
                problems.push(format!("scrolled to {value}, the buttons of the message at {} are at {}", show(&message), show(&bar)));
            }
        }
        let mut path = Vec::new();
        for _ in 0..3 {
            tab(gdk::Key::Tab);
            laid_out();
            path.push(focused());
        }
        tab(gdk::Key::ISO_Left_Tab);
        path.push(focused());
        if path != ["Copy", "Use again", "Branch from here", "Use again"] {
            problems.push(format!("Tab three times and Shift+Tab went to {path:?}"));
        }
        tab(gdk::Key::Tab);
        if !tab(gdk::Key::Tab) || find(&world.card, "message-bar").unwrap().focus_child().is_some() {
            problems.push(format!("Tab past the last button stayed: {}", focused()));
        }
        first_of::<gtk::TextView>(&main_widget(world)).unwrap().grab_focus();
        laid_out();
        if buttons(world).is_some() {
            problems.push("the buttons stay once the focus is elsewhere".into());
        }
    })
}

/// CHAT-37, CHAT-40: *Copy* copies the user's message as it was written, and a reply as markdown; *Use again* adds
/// the message to the input.
pub(super) fn messages_are_copied_and_used_again(world: &World) -> Result<(), String> {
    on_display(world, |problems| {
        let chat = find(&main_widget(world), "chat").unwrap();
        let said = all(&chat, "said").into_iter().find(|said| said.clone().downcast::<gtk::Label>().unwrap().label() == "any new jobs").unwrap();
        type_in(world, "first");
        said.grab_focus();
        laid_out();
        press(world, "Copy");
        if copied(world) != "any new jobs" {
            problems.push(format!("the message was copied as {:?}", copied(world)));
        }
        press(world, "Use again");
        if typed(world) != "first\nany new jobs" {
            problems.push(format!("used again, the input has {:?}", typed(world)));
        }
        laid_out();
        find(&chat, "ui-choices").and_then(|choices| first_of::<gtk::CheckButton>(&choices)).unwrap().grab_focus();
        laid_out();
        press(world, "Copy");
        let reply = copied(world);
        if !reply.contains("| Role | Company | Where |\n| --- | --- | --- |\n| SWE 4 | Netflix | Warsaw |") || reply.contains('{') {
            problems.push(format!("the reply was copied as {reply:?}"));
        }
    })
}

/// CHAT-41: *Branch from here* opens the conversation up to a reply, with an empty input, or up to before the user's
/// message, with that in the input: from the first one, *New conversation*. A nested subtask's messages have none.
pub(super) fn a_conversation_is_branched_from_a_message() -> Result<(), String> {
    const PICTURED: &str = "look at this\n\n[Pasted pictures, read them to see them: /a.png]";
    let world = &world_with(|dir| {
        let said = |time: f64, said: &str, reply: &str, session: &str| json!({"time": time, "said": said, "reply": reply, "session": session}).to_string();
        seed_history(&dir.join("saambha.sqlite3"), &[
            said(1_796_200_000.0, "hello", "Hi.", "own"), said(1_796_200_060.0, PICTURED, "A cat.", "own"), said(1_796_200_120.0, "thanks", "Any time.", "own"),
            said(1_796_200_030.0, "dig", "Dug.", "nested"),
        ]);
        std::fs::write(dir.join("subtasks.json"), json!({"nested": "own"}).to_string()).unwrap();
    });
    show_listing(world, true);
    on_display(world, |problems| {
        let open = |session: &str| {
            world.services.resume(session);
            type_in(world, "");
            world.panel.show(Some(&Activity::default()));
            settle(world);
            laid_out();
        };
        let messages = || {
            let chat = find(&main_widget(world), "chat").unwrap();
            let words = |class: &str| all(&chat, class).into_iter().map(|m| labels_in(&m).join("")).collect::<Vec<_>>();
            (words("said"), words("reply"))
        };
        let shown = |said: &[&str], replies: &[&str], input: &str, problems: &mut Vec<String>| {
            let (now, typed) = (messages(), typed(world));
            if now.0 != said || now.1 != replies || typed != input {
                problems.push(format!("branched, it shows {now:?} with {typed:?} in the input"));
            }
        };
        let branch = |class: &str, at: usize| {
            open("own");
            point_at(world, &all(&find(&main_widget(world), "chat").unwrap(), class)[at]);
            press(world, "Branch from here");
            wait_for(|| world.services.open.shown().as_deref() != Some("own"), "the branch to open");
            laid_out();
            settle(world);
            laid_out();
        };
        branch("reply", 1);
        shown(&["hello", PICTURED], &["Hi.", "A cat."], "", problems);
        branch("said", 1);
        shown(&["hello"], &["Hi."], "look at this", problems);
        if first_of::<gtk::Picture>(&find(&world.card, "footer").unwrap()).is_none() {
            problems.push("the message's picture isn't in the input".into());
        }
        branch("said", 0);
        if world.services.open.shown().is_some() || typed(world) != "hello" {
            problems.push(format!("from the first message, {:?} opened with {:?}", world.services.open.shown(), typed(world)));
        }
        open("nested");
        point_at(world, &all(&find(&main_widget(world), "chat").unwrap(), "reply")[0]);
        let names = buttons(world).map(|(_, names)| names).unwrap_or_default();
        if names != ["Copy"] {
            problems.push(format!("a nested subtask's reply has {names:?}"));
        }
    })
}

/// CHAT-37, CHAT-38: a message that waits is dimmed, after the others, and can be steered, edited and removed.
pub(super) fn a_waiting_message_has_its_own_buttons(world: &World) -> Result<(), String> {
    on_display(world, |problems| {
        let runs = &world.services.runs;
        let going = runs.start(CONVERSATION, true);
        let say = |said: &str| -> Run {
            runs.start_with(CONVERSATION, true, true, Default::default(), Some(Message { said: said.into(), asked: said.into(), speak: false }))
        };
        let _waiting = [say("and tea"), say("two sugars\n\n[Pasted pictures, read them to see them: /a.png]"), say("no milk")];
        let refresh = || {
            world.panel.update_status(&Activity { working: world.busy.working.clone(), ..world.services.status.activity() });
            settle(world);
            laid_out();
        };
        let dimmed = || all(&main_widget(world), "waiting").into_iter().map(|w| w.downcast::<gtk::Label>().unwrap()).collect::<Vec<_>>();
        let words = || dimmed().iter().map(|label| label.label().split('\n').next().unwrap().to_string()).collect::<Vec<_>>();
        let point_to = |n: usize| {
            world.panel.focus(); // to the end
            laid_out();
            point_at(world, dimmed()[n].upcast_ref());
        };
        going.set_unsteerable(Some("not now"));
        refresh();
        if words() != ["and tea", "two sugars", "no milk"] {
            problems.push(format!("waiting are {:?}", words()));
        }
        point_to(0);
        let names = buttons(world).map(|(_, names)| names).unwrap_or_default();
        let steer = button(&find(&world.card, "message-bar").unwrap(), "not now");
        if names != ["not now", "Edit", "Copy", "Remove"] || steer.is_none_or(|steer| steer.is_sensitive()) {
            problems.push(format!("a message that can't be steered has {names:?}"));
        }
        going.set_unsteerable(None);
        refresh();
        let picture = || first_of::<gtk::Picture>(&find(&world.card, "footer").unwrap()).and_then(|picture| picture.next_sibling());
        type_in(world, "typed");
        point_to(1);
        press(world, "Edit");
        refresh();
        if typed(world) != "two sugars\ntyped" || picture().is_none() {
            problems.push(format!("edited, the input has {:?}", typed(world)));
        }
        if let Some(remove) = picture().and_downcast::<gtk::Button>() {
            remove.emit_clicked();
        }
        point_to(0);
        press(world, "Steer: give it to the run going on");
        refresh();
        if words() != ["no milk"] || going.steering.take().as_deref() != Some("and tea") {
            problems.push(format!("steered, {:?} wait", words()));
        }
        point_to(0);
        press(world, "Remove");
        refresh();
        if !words().is_empty() {
            problems.push(format!("removed, {:?} still wait", words()));
        }
    })
}

/// CHAT-38: a long message that starts to wait, on the stage, takes all the height it needs above the live steps.
pub(super) fn a_long_waiting_message_stays_clear_of_the_live_steps() -> Result<(), String> {
    let world = world();
    world._window.set_child(None::<&gtk::Widget>);
    let stage = gtk::Fixed::new();
    stage.put(&world.card, 0.0, 0.0);
    world._window.set_child(Some(&stage));
    on_display(&world, |problems| {
        let show = |activity: &Activity| {
            world.panel.show(Some(activity));
            settle(&world);
            laid_out();
        };
        show(&Activity::default());
        let working = Activity { working: world.busy.working.clone(), ..Activity::default() };
        show(&working);
        let paragraph = "a paragraph with enough words in it to wrap over several lines of the bubble ".repeat(3);
        let said = [paragraph.trim(); 4].join("\n\n");
        show(&Activity { waiting: vec![Waiting { id: 1, conversation: CONVERSATION.into(), said, given: false }], ..working });

        let bubble = find(&main_widget(&world), "waiting").unwrap();
        let steps = all(&main_widget(&world), "steps").into_iter().find(|steps| steps.is::<gtk::Box>() && steps.get_visible()).unwrap();
        let (message, live) = (bounds(&bubble, &world.card), bounds(&steps, &world.card));
        if message.y() + message.height() > live.y() {
            problems.push(format!("the waiting message ({}) runs into the live steps ({})", super::widgets::show(&message), super::widgets::show(&live)));
        }
        walk(&main_widget(&world), &world.card, problems);
    })
}
