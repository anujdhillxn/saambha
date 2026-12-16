//! The conversation rows' menu (Pin, Unpin, Branch, Delete) on ordinary conversations (specs/chat.md CHAT-8,
//! CHAT-9), read and clicked through the accessibility tree. Needs a desktop session (or xvfb-run).

mod support;

use std::hash::{BuildHasher, RandomState};

use serde_json::{Value, json};
use support::{App, Node, desktop, eventually, named, nodes};

const BUTTON: &[&str] = &["button", "push button", "toggle button"];
/// Extents are whole pixels of a scaled layout, so an edge may land 1 px off where it's meant to be.
const ROUNDING: i64 = 1;

fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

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
    show_chat(&app).await;
    let did = format!("conversations {titles:?} listed, the pointer off the window");
    assert!(app.until(&format!("CHAT-8: {did}"), async || { let s = sidebar(&app).await; titles.iter().all(|t| s.contains(t)) }).await,
        "test setup: {did}; expected all three listed; the sidebar shows {:?}", sidebar(&app).await);
    app.pointer_away().await;
    // Keyboard focus in a row shows its button too: keep it in the command field.
    let focused = desktop(app.pid(), &["focus-field"]).await;
    assert!(focused.status.success(), "test setup: {did}; couldn't move keyboard focus to the command field: {}; on screen: {:?}", String::from_utf8_lossy(&focused.stderr), app.on_screen().await);
    let did = format!("{did}, keyboard focus in the command field");
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    let shown = app.on_screen().await;
    assert!(!shown.iter().any(|s| s == "Conversation menu"), "CHAT-8: {did}; expected no row's Conversation menu button shown while no row is hovered or focused; on screen: {shown:?}");

    let hovered = app.hover(&titles[1], "0").await.unwrap_or_else(|| panic!("CHAT-8: {did}; no row holding {:?} to hover; on screen: {:?}", titles[1], shown));
    let did = format!("{did}; hovered {:?}'s row", titles[1]);
    assert!(hovered.iter().any(|s| s == "Conversation menu"), "CHAT-8: {did}; expected a button named Conversation menu in that row; it showed {hovered:?}");
    let all = app.on_screen().await;
    assert_eq!(all.iter().filter(|s| *s == "Conversation menu").count(), 1, "CHAT-8: {did}; expected the menu button shown on the hovered row only; on screen: {all:?}");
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
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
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
async fn delete_from_a_rows_menu_toasts_undo_restores_it_and_otherwise_it_is_erased() {
    delete_undo_erase(false).await;
}

/// CHAT-9, CHAT-8
#[tokio::test]
async fn undoing_a_pinned_conversations_delete_restores_its_pin() {
    delete_undo_erase(true).await;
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

/// Deletes the open conversation ([pinned] first, or not) from its row's menu, undoes that, then
/// deletes it again and restarts. Toasts last long, so nothing races their timeout.
async fn delete_undo_erase(pinned: bool) {
    let (titles, history) = three();
    let open = history[2]["session"].as_str().unwrap().to_string();
    let (title, reply) = (titles[2].clone(), history[2]["reply"].as_str().unwrap().to_string());
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open), ("TOAST_SECONDS", TOAST_LONG)], &history).await;
    show_chat(&app).await;
    let others = [&titles[0], &titles[1]];
    let kept = async || { let s = sidebar(&app).await; if pinned { pinned_first(&s, &title, &others) } else { s.contains(&title) && !s.iter().any(|x| x == "Pinned") } };
    if pinned {
        row_menu(&app, &title, "Pin", &format!("opened ordinary conversation {title:?}")).await;
        assert!(app.until(&format!("CHAT-8: opened ordinary conversation {title:?}, picked Pin in its row menu"), kept).await, "CHAT-8: pinned {title:?}; expected it under Pinned; the sidebar shows {:?}", sidebar(&app).await);
    }
    let did = format!("toasts set to last {TOAST_LONG}s; conversations {titles:?}, {title:?} open{}; picked Delete in its row menu", if pinned { " and pinned" } else { "" });
    delete(&app, &title, &format!("opened ordinary conversation {title:?}")).await;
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
    delete(&app, &title, &format!("{did}, Undo, reopened it")).await;
    let again = format!("{did}, Undo, reopened it and picked Delete again");
    assert!(app.until(&format!("CHAT-9: {again}"), async || toast(&app, &title).await && !sidebar(&app).await.contains(&title)).await,
        "CHAT-9: {again}; expected it gone from the list with a toast \"Deleted {title}\" and Undo; on screen: {:?}", app.on_screen().await);
    let app = app.restart(&[]).await; // exiting dismisses the toast
    show_chat(&app).await;
    let did = format!("{did}, Undo, Delete again, then restarted");
    assert!(app.history().iter().all(|e| e["session"] != json!(open)), "CHAT-9: {did}; expected it erased from the history; history: {:#?}", app.history());
    assert!(eventually(async || { let s = sidebar(&app).await; !s.contains(&title) && s.contains(&titles[0]) }).await,
        "CHAT-9: {did}; expected it gone from the list, the others kept; the sidebar shows {:?}", sidebar(&app).await);
}
