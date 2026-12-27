//! The conversation rows' menu (Pin, Unpin, Branch, Delete) on ordinary conversations (specs/chat.md CHAT-8,
//! CHAT-9), read and clicked through the accessibility tree. Needs a desktop session (or xvfb-run).

mod support;

use support::word;

use std::hash::{BuildHasher, RandomState};

use serde_json::{Value, json};
use support::{App, Node, desktop, eventually, named, nodes};

const BUTTON: &[&str] = &["button", "push button", "toggle button"];
/// Extents are whole pixels of a scaled layout, so an edge may land 1 px off where it's meant to be.
const ROUNDING: i64 = 1;

/// Three conversations of one exchange each, oldest first: their titles (what was said) and history.
fn three() -> (Vec<String>, Vec<Value>) {
    let start = 1_700_000_000 + RandomState::new().hash_one(1u8) % 1_000_000;
    let history: Vec<Value> = (0..3u64).map(|i| json!({"time": start + i * 60, "said": format!("{} {} {}", word(), word(), word()),
        "reply": format!("Logged {}.", word()), "session": format!("pins-{}", word())})).collect();
    (history.iter().map(|e| e["said"].as_str().unwrap().to_string()).collect(), history)
}

async fn show_chat(app: &App) {
    let shown = async || app.on_screen().await.iter().any(|s| s == "New conversation" || s == "Conversations");
    if !eventually(shown).await { app.click_dot().await; }
}

/// The sidebar's list, as shown: what follows its New conversation button.
async fn sidebar(app: &App) -> Vec<String> {
    let shown = app.on_screen().await;
    let from = shown.iter().position(|s| s == "New conversation").map_or(shown.len(), |at| at + 1);
    shown[from..].to_vec()
}

/// Picks [item] in the menu of the sidebar row titled [title] (CHAT-8); panics, in [did]'s and CHAT-8's
/// terms, if it isn't offered.
async fn row_menu(app: &App, title: &str, item: &str, did: &str) {
    if let Err(why) = app.row_menu(title, "0", item).await {
        panic!("CHAT-8: {did}; hovered {title:?}'s row in Conversations, clicked its Conversation menu button and expected {item:?} offered: {why}");
    }
}

/// How long (SAAMBHA_TOAST_SECONDS) toasts last where a test looks at one or clicks its Undo: longer than
/// any test takes, so nothing races its timeout.
const TOAST_LONG: &str = "600";

/// Picks Delete in the menu of the row titled [title]; panics, in [did]'s terms, if it isn't offered.
async fn delete(app: &App, title: &str, did: &str) {
    row_menu(app, title, "Delete", did).await;
}

/// Whether the Deleted toast for [title] shows, with its Undo button.
async fn toast(app: &App, title: &str) -> bool {
    let shown = app.on_screen().await;
    shown.iter().any(|s| s.contains(&format!("Deleted {title}"))) && shown.iter().any(|s| s == "Undo")
}

/// Whether the chat is on New conversation, the sidebar open on Conversations: its header titled so as
/// well as the sidebar's button, nothing of [title]'s conversation (its title, its [reply]) shown but the toast.
async fn on_new_conversation(app: &App, title: &str, reply: &str) -> bool {
    let shown = app.on_screen().await;
    shown.iter().filter(|s| *s == "New conversation").count() >= 2 && !shown.iter().any(|s| s == title || s.contains(reply))
}

/// Whether [sidebar] puts [pinned] under a Pinned heading and every one of [others] under Recent after it.
fn pinned_first(sidebar: &[String], pinned: &str, others: &[&String]) -> bool {
    let at = |s: &str| sidebar.iter().position(|x| x == s);
    let (Some(p), Some(r), Some(t)) = (at("Pinned"), at("Recent"), at(pinned)) else { return false };
    p < t && t < r && others.iter().all(|o| sidebar.iter().skip(r).any(|x| x == *o))
}

/// Whether the conversation whose reply is [reply] is the one open (its reply shown).
async fn showing(app: &App, reply: &str) -> bool {
    app.on_screen().await.iter().any(|s| s.contains(reply))
}

/// CHAT-8
#[tokio::test]
async fn pin_from_a_rows_menu_lists_it_first_across_a_restart_and_unpin_undoes_it() {
    let (titles, history) = three();
    let open = history[2]["session"].as_str().unwrap().to_string(); // the newest stays open
    let open_reply = history[2]["reply"].as_str().unwrap().to_string();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open)], &history).await;
    show_chat(&app).await;
    let others = [&titles[1], &titles[2]];
    support::pages::hidden(&app, "CHAT-36: opened three conversations").await;
    let did = format!("conversations {titles:?}, {:?} open; picked Pin in the oldest, {:?}'s, row menu", titles[2], titles[0]);
    row_menu(&app, &titles[0], "Pin", &format!("conversations {titles:?}, {:?} open", titles[2])).await;
    assert!(app.until(&format!("CHAT-8: {did}"), async || pinned_first(&sidebar(&app).await, &titles[0], &others)).await,
        "CHAT-8: {did}; expected it under a Pinned heading at the top, the others under Recent; the sidebar shows {:?}", sidebar(&app).await);
    assert!(showing(&app, &open_reply).await, "CHAT-8: {did}; expected the pick to act without opening it: {:?} still open (its reply {open_reply:?} shown); on screen: {:?}", titles[2], app.on_screen().await);

    let app = app.restart(&[("OPEN_CONVERSATION", &open)]).await;
    show_chat(&app).await;
    let did = format!("{did}, then restarted");
    assert!(eventually(async || pinned_first(&sidebar(&app).await, &titles[0], &others)).await,
        "CHAT-8: {did}; expected the pin kept: it under Pinned at the top, the others under Recent; the sidebar shows {:?}", sidebar(&app).await);
    row_menu(&app, &titles[0], "Unpin", &did).await;
    assert!(app.until(&format!("CHAT-8: {did}, then picked Unpin in its row menu"), async || { let s = sidebar(&app).await; !s.iter().any(|x| x == "Pinned") && titles.iter().all(|t| s.contains(t)) }).await,
        "CHAT-8: {did}, then picked Unpin in its row menu; expected no Pinned heading, all three listed; the sidebar shows {:?}", sidebar(&app).await);
}

/// CHAT-8
#[tokio::test]
async fn a_rows_menu_button_shows_only_while_hovered_and_right_click_opens_no_menu() {
    let (titles, history) = three();
    let app = App::start("claude", &[], &history).await;
    let did = listed_unhovered(&app, &titles).await;
    let shown = app.on_screen().await;
    let hovered = app.hover(&titles[1], "0").await.unwrap_or_else(|| panic!("CHAT-8: {did}; no row holding {:?} to hover; on screen: {:?}", titles[1], shown));
    let did = format!("{did}; hovered {:?}'s row", titles[1]);
    assert!(hovered.iter().any(|s| s == "Conversation menu"), "CHAT-8: {did}; expected a button named Conversation menu in that row; it showed {hovered:?}");
    assert_eq!(rows_with_button(&app).await, vec![titles[1].clone()], "CHAT-8: {did}; expected the menu button shown on the hovered row only (left: the rows showing one)");
    let states = desktop(app.pid(), &["states", "Conversation menu"]).await;
    let states = String::from_utf8_lossy(&states.stdout).into_owned();
    assert!(states.lines().any(|l| l == "focusable"), "CHAT-8: {did}; expected its Conversation menu button keyboard-activatable (focusable); its states: {states:?}");
    // Its tooltip isn't checked: the toolkit doesn't expose tooltips to the accessibility tree.
    // Where it's drawn: on the row's second line, below the title, the last thing on that line.
    let tree = nodes(&app).await;
    let (Some(menu), Some(title)) = (named(&tree, "Conversation menu", BUTTON), tree.iter().find(|n| n.name == titles[1] && n.role != "list item")) else {
        panic!("CHAT-8: {did}; expected its Conversation menu button and its title {:?} on screen with extents; the tree has {tree:?}", titles[1]);
    };
    let row = tree.iter().filter(|n| n.role == "list item" && n.holds(menu) && n.holds(title)).min_by_key(|n| n.at[2] * n.at[3])
        .unwrap_or_else(|| panic!("CHAT-8: {did}; expected the Conversation menu button (at {:?}) and the title (at {:?}) in one list item; the tree has {tree:?}", menu.at, title.at));
    let about = format!("CHAT-8: {did}; its Conversation menu button is at {:?}, its title {:?} at {:?}, its row at {:?} (x, y, width, height)", menu.at, titles[1], title.at, row.at);
    assert!(menu.at[1] >= title.bottom() - ROUNDING, "{about}; expected the menu button on the row's second line, below the title's line");
    let after: Vec<&Node> = tree.iter().filter(|n| row.holds(n) && !n.holds(menu) && !menu.holds(n) && n.shown()
        && n.level_with(menu) && n.right() > menu.right() + ROUNDING).collect();
    assert!(after.is_empty(), "{about}; expected the menu button the last thing on its line, at its right end; right of it: {after:?}");
    app.pointer_away().await;
    let did = format!("conversations {titles:?} listed; right-clicked {:?}'s row", titles[0]);
    assert!(desktop(app.pid(), &["rightclick", &titles[0]]).await.status.success(), "test setup: {did}; couldn't right-click it");
    // By the time a row hovered after shows its button, the app has handled the right-click.
    hidden_by_then(&app, &titles[2], &[], &did, "no row's menu button but the hovered one's").await;
    let shown = app.on_screen().await;
    let offered: Vec<&String> = shown.iter().filter(|s| ["Pin", "Unpin", "Branch", "Delete"].contains(&s.as_str())).collect();
    assert!(offered.is_empty(), "CHAT-8: {did}; expected no menu opened; it shows {offered:?}; on screen: {shown:?}");
}

/// CHAT-8
#[tokio::test]
async fn branch_from_a_rows_menu_opens_a_copy_with_its_history_sending_nothing() {
    let (titles, history) = three();
    let open = history[2]["session"].as_str().unwrap().to_string();
    let source = history[0]["session"].as_str().unwrap().to_string();
    let (said, reply) = (titles[0].clone(), history[0]["reply"].as_str().unwrap().to_string());
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open)], &history).await;
    show_chat(&app).await;
    let did = format!("conversations {titles:?}, {:?} open; picked Branch in {said:?}'s row menu", titles[2]);
    row_menu(&app, &said, "Branch", &format!("conversations {titles:?}, {:?} open", titles[2])).await;
    assert!(app.until(&format!("CHAT-8: {did}"), async || showing(&app, &reply).await).await,
        "CHAT-8: {did}; expected the copy shown, with its history (the reply {reply:?}); on screen: {:?}", app.on_screen().await);
    let copies = async || sidebar(&app).await.iter().filter(|s| **s == said).count();
    assert!(eventually(async || copies().await >= 2).await,
        "CHAT-8: {did}; expected a copy listed under the same title as the original, both in Conversations; the sidebar shows {:?}", sidebar(&app).await);
    let copied = async || app.history().into_iter().any(|e| e["session"] != json!(source) && e["said"] == json!(said) && e["reply"] == json!(reply));
    assert!(eventually(copied).await, "CHAT-8: {did}; expected a copy of {source}'s history in a conversation of its own; history: {:#?}", app.history());
    assert!(app.history().iter().any(|e| e["session"] == json!(source)), "CHAT-8: {did}; expected the original {source} kept; history: {:#?}", app.history());
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let calls = app.file("agent/claude_calls.jsonl");
    assert!(calls.trim().is_empty(), "CHAT-8: {did}; expected nothing sent to the agent; it was run: {calls}");
}

/// CHAT-9
#[tokio::test]
async fn deleting_a_conversation_that_isnt_open_keeps_the_open_one() {
    let (titles, history) = three();
    let open = history[2]["session"].as_str().unwrap().to_string();
    let open_reply = history[2]["reply"].as_str().unwrap().to_string();
    let gone = history[0]["session"].as_str().unwrap().to_string();
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open), ("TOAST_SECONDS", TOAST_LONG)], &history).await;
    show_chat(&app).await;
    let did = format!("toasts set to last {TOAST_LONG}s; conversations {titles:?}, {:?} open; picked Delete in {:?}'s row menu", titles[2], titles[0]);
    delete(&app, &titles[0], &format!("conversations {titles:?}, {:?} open", titles[2])).await;
    assert!(app.until(&format!("CHAT-9: {did}"), async || toast(&app, &titles[0]).await).await,
        "CHAT-9: {did}; expected a toast \"Deleted {}\" with Undo; on screen: {:?}", titles[0], app.on_screen().await);
    assert!(eventually(async || !sidebar(&app).await.contains(&titles[0])).await, "CHAT-9: {did}; expected it gone from the list; the sidebar shows {:?}", sidebar(&app).await);
    assert!(showing(&app, &open_reply).await, "CHAT-9: {did}; expected {:?} kept open (its reply {open_reply:?} shown); on screen: {:?}", titles[2], app.on_screen().await);
    let app = app.restart(&[]).await; // exiting dismisses the toast
    let did = format!("{did}, then restarted");
    let h = app.history();
    assert!(h.iter().all(|e| e["session"] != json!(gone)) && h.iter().any(|e| e["session"] == json!(open)),
        "CHAT-9: {did}; expected {gone} erased and {open} kept in the history; history: {h:#?}");
}

/// CHAT-7, CHAT-9
#[tokio::test]
async fn the_delete_toast_dismisses_itself_after_its_seconds_and_the_conversation_is_erased() {
    let (titles, history) = three();
    let gone = history[0]["session"].as_str().unwrap().to_string();
    let seconds = 6 + RandomState::new().hash_one(2u8) % 5; // 6 to 10
    let app = App::start("claude", &[("TOAST_SECONDS", &seconds.to_string())], &history).await;
    show_chat(&app).await;
    let did = format!("SAAMBHA_TOAST_SECONDS={seconds}; conversations {titles:?}; picked Delete in {:?}'s row menu", titles[0]);
    delete(&app, &titles[0], &format!("conversations {titles:?}")).await;
    let picked = std::time::Instant::now();
    assert!(eventually(async || toast(&app, &titles[0]).await).await,
        "CHAT-9: {did}; expected a toast \"Deleted {}\" with Undo; on screen: {:?}", titles[0], app.on_screen().await);
    let shown_by = picked.elapsed();
    // Still up well short of its seconds; gone a little after them.
    let early = std::time::Duration::from_secs(seconds - 3);
    if shown_by < early {
        tokio::time::sleep(early - shown_by).await;
        assert!(toast(&app, &titles[0]).await, "CHAT-7: {did}; expected the toast still up {}s after the pick (it lasts {seconds}s); on screen: {:?}", early.as_secs(), app.on_screen().await);
    }
    let deadline = picked + std::time::Duration::from_secs(seconds + 4);
    let mut up = true;
    while std::time::Instant::now() < deadline {
        up = app.on_screen().await.iter().any(|s| s.contains(&format!("Deleted {}", titles[0])));
        if !up { break; }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    assert!(!up, "CHAT-7: {did}; expected the toast to dismiss itself after {seconds}s; it was still up {:.1}s after the pick; on screen: {:?}", picked.elapsed().as_secs_f64(), app.on_screen().await);
    let did = format!("{did}, and its toast dismissed itself");
    assert!(eventually(async || app.history().iter().all(|e| e["session"] != json!(gone))).await,
        "CHAT-9: {did}; expected {gone} erased from the history; history: {:#?}", app.history());
}

/// CHAT-8, CHAT-9
#[tokio::test]
async fn undo_restores_the_open_conversation_before_and_after_pinning_then_delete_erases_it() {
    let (titles, history) = three();
    let open = history[2]["session"].as_str().unwrap().to_string();
    let (title, reply) = (titles[2].clone(), history[2]["reply"].as_str().unwrap().to_string());
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open), ("TOAST_SECONDS", TOAST_LONG)], &history).await;
    show_chat(&app).await;
    let others = [&titles[0], &titles[1]];
    for pinned in [false, true] {
        let kept = async || { let s = sidebar(&app).await; if pinned { pinned_first(&s, &title, &others) } else { s.contains(&title) && !s.iter().any(|x| x == "Pinned") } };
        if pinned {
            row_menu(&app, &title, "Pin", &format!("opened ordinary conversation {title:?}")).await;
            assert!(app.until(&format!("CHAT-8: opened ordinary conversation {title:?}, picked Pin in its row menu"), kept).await, "CHAT-8: pinned {title:?}; expected it under Pinned; the sidebar shows {:?}", sidebar(&app).await);
        }
        let did = format!("toasts set to last {TOAST_LONG}s; conversations {titles:?}, {title:?} open{}; picked Delete in its row menu", if pinned { " and pinned" } else { "" });
        delete(&app, &title, &did).await;
        assert!(app.until(&format!("CHAT-9: {did}"), async || toast(&app, &title).await).await,
            "CHAT-9: {did}; expected a toast \"Deleted {title}\" with an Undo button; on screen: {:?}", app.on_screen().await);
        assert!(eventually(async || !sidebar(&app).await.contains(&title) && on_new_conversation(&app, &title, &reply).await).await,
            "CHAT-9: {did}; expected it gone from the list and the chat on New conversation (its title and reply {reply:?} no longer shown, but in the toast); on screen: {:?}", app.on_screen().await);

        app.click("Undo").await;
        assert!(app.until(&format!("CHAT-9: {did}, then clicked Undo"), kept).await,
            "CHAT-9: {did}, then clicked Undo on its toast; expected it back{}; the sidebar shows {:?}", if pinned { ", still pinned (under Pinned at the top)" } else { ", unpinned" }, sidebar(&app).await);
        assert!(app.history().iter().any(|e| e["session"] == json!(open)), "CHAT-9: {did}, then clicked Undo; expected its history kept; history: {:#?}", app.history());

        app.pick(&title).await;
        assert!(eventually(async || showing(&app, &reply).await).await, "CHAT-9: {did}, Undo, then picked it; expected its history ({reply:?}) shown; on screen: {:?}", app.on_screen().await);
    }

    let did = format!("conversations {titles:?}; deleted, restored and reopened {title:?} first unpinned, then pinned");
    delete(&app, &title, &did).await;
    let again = format!("{did}, then picked Delete again");
    assert!(app.until(&format!("CHAT-9: {again}"), async || toast(&app, &title).await && !sidebar(&app).await.contains(&title)).await,
        "CHAT-9: {again}; expected it gone from the list with a toast \"Deleted {title}\" and Undo; on screen: {:?}", app.on_screen().await);
    let app = app.restart(&[]).await; // exiting dismisses the toast
    show_chat(&app).await;
    let did = format!("{again}, then restarted");
    assert!(app.history().iter().all(|e| e["session"] != json!(open)), "CHAT-9: {did}; expected it erased from the history; history: {:#?}", app.history());
    assert!(eventually(async || { let s = sidebar(&app).await; !s.contains(&title) && s.contains(&titles[0]) }).await,
        "CHAT-9: {did}; expected it gone from the list, the others kept; the sidebar shows {:?}", sidebar(&app).await);
}

/// Presses [key] on the keyboard in the app's window; panics, in [did]'s terms, if it couldn't.
async fn key(app: &App, key: &str, did: &str) {
    let out = desktop(app.pid(), &["key", key]).await;
    assert!(out.status.success(), "test setup: {did}; couldn't press {key}: {}", String::from_utf8_lossy(&out.stderr));
}

/// What holds keyboard focus (its role and name) and, if it's in a list row, every name in that row.
async fn focus(app: &App) -> (String, Option<Vec<String>>) {
    let out = String::from_utf8_lossy(&desktop(app.pid(), &["focus"]).await.stdout).into_owned();
    let mut lines = out.lines();
    let what = lines.next().unwrap_or("").split('\t').take(2).collect::<Vec<_>>().join(" ");
    let row = (lines.next() == Some("in row:")).then(|| lines.map(String::from).collect());
    (what, row)
}

/// Presses Tab and waits for keyboard focus to move; where it went. Panics, in [did]'s terms, if it didn't move.
async fn tab(app: &App, did: &str) -> (String, Option<Vec<String>>) {
    let before = focus(app).await;
    key(app, "Tab", did).await;
    assert!(app.until(&format!("CHAT-8: {did}"), async || focus(app).await != before).await,
        "CHAT-8: {did}; pressed Tab and expected keyboard focus to move (the menu button supports keyboard activation); it stayed on {before:?}");
    focus(app).await
}

/// Presses Tab until keyboard focus is in [target]'s row (any of [titles]' rows if None; up to 60 times); that
/// row's title. Wherever Tab lands in a row on the way, that row alone shows its menu button (CHAT-8: focus in
/// it moved there by keyboard; the pointer is to be off the window).
async fn tab_into_row(app: &App, titles: &[String], target: Option<&String>, did: &str) -> String {
    let mut path = Vec::new();
    for _ in 0..60 {
        let (what, row) = tab(app, did).await;
        path.push(what.clone());
        let Some(landed) = row.and_then(|r| titles.iter().find(|t| r.contains(t)).cloned()) else { continue };
        let did = format!("{did}; pressed Tab, focus going through {path:?}, landing in {landed:?}'s row");
        buttons_on(app, &[&landed], &did, "it shown on the row Tab moved focus to").await;
        if target.is_none_or(|t| *t == landed) { return landed; }
    }
    panic!("CHAT-8: {did}; pressed Tab 60 times and expected keyboard focus to reach {}; focus went through {path:?}",
        target.map_or("a conversation's row".to_string(), |t| format!("{t:?}'s row")));
}

/// The titles of the rows showing a Conversation menu button: buttons in list rows only, since the button's
/// tooltip shows the same text elsewhere on screen.
async fn rows_with_button(app: &App) -> Vec<String> {
    String::from_utf8_lossy(&desktop(app.pid(), &["rowbuttons"]).await.stdout).lines().map(String::from).collect()
}

/// Waits for exactly [want]'s rows to show a menu button; panics with [did] and [expected] otherwise.
async fn buttons_on(app: &App, want: &[&String], did: &str, expected: &str) {
    let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
    let same = |rows: &[String]| { let mut a = rows.to_vec(); let mut b = want.clone(); a.sort(); b.sort(); a == b };
    if !app.until(&format!("CHAT-8: {did}"), async || same(&rows_with_button(app).await)).await {
        panic!("CHAT-8: {did}; expected {expected}: the menu button shown on {want:?}' rows only; rows showing one: {:?}; focus on {:?}", rows_with_button(app).await, focus(app).await);
    }
}

/// Hidden, without waiting a while: hovers [other]'s row and waits for its button, by which time the app has handled
/// the change before; then exactly [other]'s and [also]'s rows must show one.
async fn hidden_by_then(app: &App, other: &String, also: &[&String], did: &str, expected: &str) {
    let hovered = app.hover(other, "0").await;
    assert!(hovered.is_some(), "test setup: {did}; no row holding {other:?} to hover");
    if !app.until(&format!("CHAT-8: {did}"), async || rows_with_button(app).await.contains(other)).await {
        panic!("CHAT-8: {did}, then hovered {other:?}'s row; expected its menu button shown; rows showing one: {:?}", rows_with_button(app).await);
    }
    let mut want: Vec<String> = also.iter().map(|s| s.to_string()).chain([other.clone()]).collect();
    let mut rows = rows_with_button(app).await;
    want.sort();
    rows.sort();
    assert_eq!(rows, want, "CHAT-8: {did}, then hovered {other:?}'s row and it showed its menu button; expected {expected} by then (left: the rows showing one; focus on {:?})", focus(app).await);
}

/// Whether a row's menu shows (offers Branch and Delete).
async fn menu_open(app: &App) -> bool {
    let shown = app.on_screen().await;
    shown.iter().any(|s| s == "Branch") && shown.iter().any(|s| s == "Delete")
}

/// Clicks, with the mouse, [title]'s Conversation menu button, as hovered, and waits for its menu.
async fn click_menu(app: &App, title: &str, did: &str) {
    let out = desktop(app.pid(), &["rowclick", title, "0"]).await;
    assert!(out.status.success(), "CHAT-8: {did}; hovered {title:?}'s row and expected a Conversation menu button to click; the row showed {:?}", String::from_utf8_lossy(&out.stdout));
    assert!(app.until(&format!("CHAT-8: {did}"), async || menu_open(app).await).await,
        "CHAT-8: {did}; expected its menu opened (Pin, Branch, Delete); on screen: {:?}", app.on_screen().await);
    let shown=app.on_screen().await;
    assert!(!shown.iter().any(|s|s=="Open in artifact"), "CHAT-8 ART-17: {did}; no artifacts exist, expected no Open in artifact on {title}; saw {shown:?}");
}

/// Waits for the row menu to close after [did].
async fn menu_closed(app: &App, did: &str) {
    assert!(app.until(&format!("CHAT-8: {did}"), async || !menu_open(app).await).await, "CHAT-8: {did}; expected the menu closed; on screen: {:?}", app.on_screen().await);
}

/// Three conversations listed, the pointer off the window, keyboard focus in the command field, no row showing
/// its menu button.
async fn listed_unhovered(app: &App, titles: &[String]) -> String {
    show_chat(app).await;
    let did = format!("conversations {titles:?} listed, the pointer off the window");
    assert!(app.until(&format!("CHAT-8: {did}"), async || { let s = sidebar(app).await; titles.iter().all(|t| s.contains(t)) }).await,
        "test setup: {did}; expected all three listed; the sidebar shows {:?}", sidebar(app).await);
    app.pointer_away().await;
    // The field's accessible may be replaced as it's found: try again.
    let focused = eventually(async || desktop(app.pid(), &["focus-field"]).await.status.success()).await;
    assert!(focused, "test setup: {did}; couldn't move keyboard focus to the command field: {}", String::from_utf8_lossy(&desktop(app.pid(), &["focus-field"]).await.stderr));
    app.pointer_away().await;
    let did = format!("{did}, keyboard focus in the command field");
    let rows = rows_with_button(app).await;
    assert!(rows.is_empty(), "CHAT-8: {did}; expected no row's Conversation menu button shown while no row is hovered, focused or has its menu open; rows showing one: {rows:?}");
    did
}

/// CHAT-8
#[tokio::test]
async fn after_a_click_that_takes_no_focus_tabbing_into_a_row_shows_its_button_which_opens_the_menu_from_the_keyboard() {
    let (titles, history) = three();
    let app = App::start("claude", &[], &history).await;
    let mut did = listed_unhovered(&app, &titles).await;
    // A click that takes no focus first: on the empty chat's placeholder.
    let placeholder = "Your commands and Saambha's replies show up here";
    let before = focus(&app).await;
    assert!(desktop(app.pid(), &["clicknode", placeholder]).await.status.success(), "test setup: {did}; couldn't click {placeholder:?}; on screen: {:?}", app.on_screen().await);
    assert_eq!(focus(&app).await, before, "test setup: {did}, then clicked {placeholder:?}; expected it to take no focus");
    did = format!("{did}; clicked {placeholder:?} (which takes no focus)");
    let title = tab_into_row(&app, &titles, None, &did).await;
    did = format!("{did}, then pressed Tab until focus was in {title:?}'s row, the pointer off the window");
    buttons_on(&app, &[&title], &did, "it shown while keyboard focus, moved there by keyboard, is in the row").await;

    // On to the button itself, and open the menu with the keyboard.
    let mut on = focus(&app).await;
    for _ in 0..10 {
        if on.0.ends_with(" Conversation menu") { break; }
        on = tab(&app, &did).await;
    }
    assert!(on.0.ends_with(" Conversation menu") && on.1.as_ref().is_some_and(|r| r.contains(&title)),
        "CHAT-8: {did}, then pressed Tab on; expected keyboard focus to reach the row's Conversation menu button; focus is on {on:?}");
    did = format!("{did}, Tabbed on to its Conversation menu button and pressed Return");
    key(&app, "Return", &did).await;
    assert!(app.until(&format!("CHAT-8: {did}"), async || menu_open(&app).await).await,
        "CHAT-8: {did}; expected its menu opened (Pin, Branch, Delete); on screen: {:?}", app.on_screen().await);
    buttons_on(&app, &[&title], &did, "it kept shown while its menu is open").await;

    did = format!("{did}, then pressed Escape and moved keyboard focus to the command field");
    key(&app, "Escape", &did).await;
    menu_closed(&app, &did).await;
    let focused = desktop(app.pid(), &["focus-field"]).await;
    assert!(focused.status.success(), "test setup: {did}; couldn't move keyboard focus to the command field: {}", String::from_utf8_lossy(&focused.stderr));
    let other = titles.iter().find(|t| **t != title).unwrap();
    hidden_by_then(&app, other, &[], &did, &format!("{title:?}'s hidden, no longer hovered, focused or with its menu open")).await;
}

/// CHAT-8
#[tokio::test]
async fn after_a_click_opens_a_rows_menu_its_button_shows_while_open_and_hides_once_closed_with_the_pointer_off() {
    let (titles, history) = three();
    let app = App::start("claude", &[], &history).await;
    let base = listed_unhovered(&app, &titles).await;
    let did = format!("{base}; clicked {:?}'s Conversation menu button with the mouse, then moved the pointer off the window", titles[1]);
    click_menu(&app, &titles[1], &did).await;
    app.pointer_away().await;
    assert!(menu_open(&app).await, "CHAT-8: {did}; expected the menu still open; on screen: {:?}", app.on_screen().await);
    buttons_on(&app, &[&titles[1]], &did, "it kept shown while its menu is open").await;
    let did = format!("{did}, then pressed Escape to close the menu");
    key(&app, "Escape", &did).await;
    menu_closed(&app, &did).await;
    hidden_by_then(&app, &titles[2], &[], &did,
        &format!("{:?}'s hidden, its menu closed with the pointer off the row (focus left there by a click doesn't keep it shown)", titles[1])).await;

    // Closed with the pointer still on the row: shown while hovered, hidden once the pointer leaves.
    app.pointer_away().await;
    let did = format!("{base}; clicked {:?}'s Conversation menu button with the mouse, then pressed Escape with the pointer still on it", titles[0]);
    click_menu(&app, &titles[0], &did).await;
    key(&app, "Escape", &did).await;
    menu_closed(&app, &did).await;
    buttons_on(&app, &[&titles[0]], &did, "it shown while the row is hovered").await;
    hidden_by_then(&app, &titles[2], &[], &format!("{did}, then moved the pointer off the row"),
        &format!("{:?}'s hidden as soon as the pointer left the row", titles[0])).await;
}

/// CHAT-8
#[tokio::test]
async fn tabbing_into_a_row_then_clicking_its_menu_hides_the_button_once_closed_by_mouse_with_the_pointer_off() {
    let (titles, history) = three();
    let app = App::start("claude", &[], &history).await;
    let base = listed_unhovered(&app, &titles).await;
    let title = tab_into_row(&app, &titles, None, &base).await;
    let did = format!("{base}; pressed Tab until focus was in {title:?}'s row, then clicked its Conversation menu button with the mouse");
    click_menu(&app, &title, &did).await;
    let did = format!("{did}, then closed the menu with a mouse click outside the window, leaving the pointer there");
    assert!(desktop(app.pid(), &["clickaway"]).await.status.success(), "test setup: {did}; couldn't click");
    menu_closed(&app, &did).await;
    let other = titles.iter().find(|t| **t != title).unwrap();
    hidden_by_then(&app, other, &[], &did,
        &format!("{title:?}'s hidden, the pointer off it: focus last moved there by a click, not the keyboard")).await;
}

/// CHAT-8
#[tokio::test]
async fn clicking_a_rows_menu_button_then_tabbing_shows_the_button_where_focus_lands() {
    let (titles, history) = three();
    let app = App::start("claude", &[], &history).await;
    let base = listed_unhovered(&app, &titles).await;
    // Focus into the row by a click: on its menu button; the menu closed with Escape, focus stays in the row.
    let did = format!("{base}; clicked {:?}'s Conversation menu button with the mouse, pressed Escape", titles[1]);
    click_menu(&app, &titles[1], &did).await;
    key(&app, "Escape", &did).await;
    menu_closed(&app, &did).await;
    let in_row = async || focus(&app).await.1.is_some_and(|r| r.contains(&titles[1]));
    let left = app.until(&format!("CHAT-8: {did}"), in_row).await;
    let (what, row) = focus(&app).await;
    assert!(left, "test setup: {did}; expected keyboard focus left in the row by the click; focus is on {what:?}, in a row showing {row:?}");
    let did = format!("{did} (focus left on {what:?} in the row by the click)");
    hidden_by_then(&app, &titles[2], &[], &format!("{did}, then moved the pointer off the row"),
        &format!("{:?}'s hidden: focus moved there by a click, the pointer off it", titles[1])).await;
    app.pointer_away().await;
    // Tab from the row: its button, hidden, is no Tab stop, so focus can't move within the row; Tab on round
    // until it's back in the clicked row, each row it lands in showing its button.
    let did = format!("{did}, moved the pointer off the window, then pressed Tab until focus was back in that row");
    tab_into_row(&app, &titles, Some(&titles[1]), &did).await;
}

/// CHAT-8
#[tokio::test]
async fn a_click_inside_a_row_that_takes_no_focus_then_tabbing_back_into_it_shows_its_button() {
    let (titles, history) = three();
    let app = App::start("claude", &[], &history).await;
    let base = listed_unhovered(&app, &titles).await;
    // Inside the row: its date, a label.
    let item = String::from_utf8_lossy(&desktop(app.pid(), &["item", &titles[1]]).await.stdout).into_owned();
    let date = item.lines().filter(|l| !l.starts_with("state: ") && *l != "--").find(|l| *l != titles[1] && *l != "Conversation menu").map(String::from)
        .unwrap_or_else(|| panic!("test setup: {base}; expected {:?}'s row to show a date beside its title; it shows {item:?}", titles[1]));
    let before = focus(&app).await;
    assert!(desktop(app.pid(), &["clicknode", &date]).await.status.success(), "test setup: {base}; couldn't click {date:?} in {:?}'s row", titles[1]);
    let after = focus(&app).await;
    let did = format!("{base}; clicked {date:?} inside {:?}'s row with the mouse, the pointer then off the window (focus went from {before:?} to {after:?})", titles[1]);
    hidden_by_then(&app, &titles[2], &[], &did, &format!("{:?}'s hidden: no focus moved into it by keyboard, the pointer off it", titles[1])).await;
    app.pointer_away().await;
    let did = format!("{did}; then pressed Tab until focus was in that row");
    tab_into_row(&app, &titles, Some(&titles[1]), &did).await;
}

/// CHAT-36, CHAT-8
#[tokio::test]
async fn pinned_first_across_conversation_pages() {
    let history: Vec<Value> = (0..25).map(|i| json!({"time": 1_700_000_000 + i*60,
        "said": format!("chat {}", word()), "reply": word(), "session": word()})).collect();
    let mut names: Vec<_> = history.iter().rev().map(|e| e["said"].as_str().unwrap().to_owned()).collect();
    let app = App::start("claude", &[("OPEN_CONVERSATION", history[24]["session"].as_str().unwrap())], &history).await;
    show_chat(&app).await;
    support::pages::pop_out(&app, "CHAT-36").await;
    row_menu(&app, &names[1], "Pin", "CHAT-36: opened 25 conversations").await;
    names.swap(0,1);
    assert!(eventually(async || sidebar(&app).await.contains(&"Pinned".to_string())).await,
        "CHAT-36: pinned {}; expected Pinned heading; got {:?}", names[0], sidebar(&app).await);
    support::pages::check(&app, "CHAT-36", &names).await;
}
