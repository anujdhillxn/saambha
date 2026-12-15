//! The header menu's Pin, Unpin and Delete on ordinary conversations (specs/chat.md CHAT-8, CHAT-9), read
//! and clicked through the accessibility tree. Needs a desktop session (or xvfb-run).

mod support;

use std::hash::{BuildHasher, RandomState};

use serde_json::{Value, json};
use support::{App, desktop, eventually};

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

/// Picks [item] in the open conversation's header Menu; whether it was offered.
async fn header_menu(app: &App, item: &str) -> bool {
    let _ = desktop(app.pid(), &["click", "Menu"]).await;
    let offered = eventually(async || app.on_screen().await.iter().any(|s| s == item)).await;
    if offered { app.click(item).await; } else { let _ = desktop(app.pid(), &["click", "Menu"]).await; }
    offered
}

/// Whether [sidebar] puts [pinned] under a Pinned heading and every one of [others] under Recent after it.
fn pinned_first(sidebar: &[String], pinned: &str, others: &[&String]) -> bool {
    let at = |s: &str| sidebar.iter().position(|x| x == s);
    let (Some(p), Some(r), Some(t)) = (at("Pinned"), at("Recent"), at(pinned)) else { return false };
    p < t && t < r && others.iter().all(|o| sidebar.iter().skip(r).any(|x| x == *o))
}

/// Whether the Deleted toast for [title] shows, with its Undo button.
async fn toast(app: &App, title: &str) -> bool {
    let shown = app.on_screen().await;
    shown.iter().any(|s| s.contains(&format!("Deleted {title}"))) && shown.iter().any(|s| s == "Undo")
}

/// CHAT-8
#[tokio::test]
async fn pin_from_the_header_menu_lists_it_first_across_a_restart_and_unpin_undoes_it() {
    let (titles, history) = three();
    let open = history[0]["session"].as_str().unwrap().to_string(); // the oldest, so pinning moves it
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open)], &history).await;
    show_chat(&app).await;
    let others = [&titles[1], &titles[2]];
    let did = format!("conversations {titles:?}, {:?} open; picked Pin in the header Menu", titles[0]);
    assert!(header_menu(&app, "Pin").await, "CHAT-8: opened ordinary conversation {:?}; expected Pin in the header Menu; on screen: {:?}", titles[0], app.on_screen().await);
    assert!(app.until(&format!("CHAT-8: {did}"), async || pinned_first(&sidebar(&app).await, &titles[0], &others)).await,
        "CHAT-8: {did}; expected it under a Pinned heading at the top, the others under Recent; the sidebar shows {:?}", sidebar(&app).await);

    let app = app.restart(&[("OPEN_CONVERSATION", &open)]).await;
    show_chat(&app).await;
    let did = format!("{did}, then restarted");
    assert!(eventually(async || pinned_first(&sidebar(&app).await, &titles[0], &others)).await,
        "CHAT-8: {did}; expected the pin kept: it under Pinned at the top, the others under Recent; the sidebar shows {:?}", sidebar(&app).await);
    assert!(header_menu(&app, "Unpin").await, "CHAT-8: {did}; expected Unpin in the header Menu; on screen: {:?}", app.on_screen().await);
    assert!(app.until(&format!("CHAT-8: {did}, then picked Unpin"), async || { let s = sidebar(&app).await; !s.iter().any(|x| x == "Pinned") && titles.iter().all(|t| s.contains(t)) }).await,
        "CHAT-8: {did}, then picked Unpin; expected no Pinned heading, all three listed; the sidebar shows {:?}", sidebar(&app).await);
}

/// CHAT-9
#[tokio::test]
async fn delete_from_the_header_menu_toasts_undo_restores_it_and_otherwise_it_is_erased() {
    delete_undo_erase(false).await;
}

/// CHAT-9, CHAT-8
#[tokio::test]
async fn undoing_a_pinned_conversations_delete_restores_its_pin() {
    delete_undo_erase(true).await;
}

/// Deletes the open conversation ([pinned] first, or not) from the header Menu, undoes that, then
/// deletes it again and restarts.
async fn delete_undo_erase(pinned: bool) {
    let (titles, history) = three();
    let open = history[2]["session"].as_str().unwrap().to_string();
    let (title, reply) = (titles[2].clone(), history[2]["reply"].as_str().unwrap().to_string());
    let app = App::start("claude", &[("OPEN_CONVERSATION", &open)], &history).await;
    show_chat(&app).await;
    let others = [&titles[0], &titles[1]];
    let kept = async || { let s = sidebar(&app).await; if pinned { pinned_first(&s, &title, &others) } else { s.contains(&title) && !s.iter().any(|x| x == "Pinned") } };
    if pinned {
        assert!(header_menu(&app, "Pin").await, "CHAT-8: opened ordinary conversation {title:?}; expected Pin in the header Menu; on screen: {:?}", app.on_screen().await);
        assert!(app.until(&format!("CHAT-8: opened ordinary conversation {title:?}, picked Pin in the header Menu"), kept).await, "CHAT-8: pinned {title:?}; expected it under Pinned; the sidebar shows {:?}", sidebar(&app).await);
    }
    let did = format!("conversations {titles:?}, {title:?} open{}; picked Delete in the header Menu", if pinned { " and pinned" } else { "" });
    assert!(header_menu(&app, "Delete").await, "CHAT-8: opened ordinary conversation {title:?}; expected Delete in the header Menu; on screen: {:?}", app.on_screen().await);
    assert!(app.until(&format!("CHAT-9: {did}"), async || toast(&app, &title).await).await,
        "CHAT-9: {did}; expected a toast \"Deleted {title}\" with an Undo button; on screen: {:?}", app.on_screen().await);
    let gone = async || { let s = app.on_screen().await; !sidebar(&app).await.contains(&title) && !s.iter().any(|x| x.contains(&reply)) };
    assert!(eventually(gone).await, "CHAT-9: {did}; expected it gone from the list and the chat switched to New conversation (its reply {reply:?} no longer shown); on screen: {:?}", app.on_screen().await);

    app.click("Undo").await;
    assert!(app.until(&format!("CHAT-9: {did}, then clicked Undo"), kept).await,
        "CHAT-9: {did}, then clicked Undo; expected it back{}; the sidebar shows {:?}", if pinned { ", still pinned (under Pinned at the top)" } else { ", unpinned" }, sidebar(&app).await);
    assert!(app.history().iter().any(|e| e["session"] == json!(open)), "CHAT-9: {did}, then clicked Undo; expected its history kept; history: {:#?}", app.history());

    app.pick(&title).await;
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&reply))).await, "CHAT-9: {did}, Undo, then picked it; expected its history ({reply:?}) shown; on screen: {:?}", app.on_screen().await);
    assert!(header_menu(&app, "Delete").await, "CHAT-8: {did}, Undo, reopened it; expected Delete in the header Menu; on screen: {:?}", app.on_screen().await);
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
