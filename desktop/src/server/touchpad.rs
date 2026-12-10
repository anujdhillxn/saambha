//! The apps' touchpad: a WebSocket that moves, clicks and scrolls a virtual mouse on the desktop.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::response::Response;
use serde_json::Value;

use crate::server::mouse::play;
use crate::services::Services;

/// The apps' touchpad: moves, clicks and scrolls a mouse on the desktop while it's connected. Each
/// message says when it happened on the device ("t", in ms), so it's played at that pace.
pub async fn touchpad(State(s): State<Arc<Services>>, ConnectInfo(from): ConnectInfo<SocketAddr>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| move_the_mouse(s, from.ip().to_canonical(), socket))
}

/// [error]'s description, without the "(os error 13)".
fn describe(error: &std::io::Error) -> String {
    let text = error.to_string();
    text.split(" (os error").next().unwrap_or(&text).to_string()
}

async fn move_the_mouse(s: Arc<Services>, from: IpAddr, mut socket: WebSocket) {
    let mut mouse = match (s.mouse)() {
        Ok(mouse) => mouse,
        Err(e) => {
            log::warn!("MOUSE: can't make a mouse: {e}");
            let close = CloseFrame { code: 1011, reason: format!("Can't control the mouse: {}", describe(&e)).into() };
            let _ = socket.send(Message::Close(Some(close))).await;
            return;
        }
    };
    log::info!("MOUSE: {from} connected");
    let start = Instant::now();
    let mut pacer = (s.pacer)();
    let (moves, mut to_play) = tokio::sync::mpsc::unbounded_channel::<(f64, Value)>();
    let receiving = tokio::spawn(async move {
        while let Some(Ok(message)) = socket.recv().await {
            let Message::Text(text) = message else { continue };
            let Ok(message) = serde_json::from_str::<Value>(&text) else { continue };
            let arrived = start.elapsed().as_secs_f64();
            let play_at = message["t"].as_f64().map_or(arrived, |happened| pacer.play_at(happened / 1000.0, arrived));
            let _ = moves.send((play_at, message));
        }
    });
    // What's left to play when it disconnects is played first.
    while let Some((play_at, message)) = to_play.recv().await {
        tokio::time::sleep_until((start + Duration::from_secs_f64(play_at.max(0.0))).into()).await;
        if let Err(e) = play(mouse.as_mut(), &message) {
            log::warn!("MOUSE: {e}");
        }
    }
    let _ = receiving.await;
    log::info!("MOUSE: {from} disconnected");
}


#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use serde_json::json;

    use super::*;
    use crate::server::api::tests::{lan, local, paired, serve_as};
    use crate::services::fakes::world;

    type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    async fn touchpad(address: SocketAddr, token: Option<&str>) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut request = format!("ws://{address}/mouse").into_client_request().unwrap();
        if let Some(token) = token {
            request.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
        }
        // Without Nagle's algorithm holding small writes back, as the apps open it.
        tokio_tungstenite::connect_async_with_config(request, None, true).await.map(|(socket, _)| socket)
    }

    async fn send(socket: &mut Socket, message: Value) {
        use futures_util::SinkExt;
        socket.send(tokio_tungstenite::tungstenite::Message::text(message.to_string())).await.unwrap();
    }

    async fn wait_until(condition: impl Fn() -> bool) -> bool {
        for _ in 0..250 {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    #[tokio::test]
    async fn the_touchpad_moves_clicks_and_scrolls_the_mouse_while_its_there() {
        let w = world();
        let token = paired(&w);
        let mut socket = touchpad(serve_as(&w, lan()).await, Some(&token)).await.unwrap();

        for message in [json!({"type": "move", "dx": 12, "dy": -3, "t": 1000}), json!({"type": "click", "button": "left", "t": 1010}),
                        json!({"type": "click", "button": "right", "t": 1020}), json!({"type": "scroll", "notches": -2, "t": 1030}),
                        json!({"type": "teleport"}), json!({"type": "move", "dx": "far"})] {
            send(&mut socket, message).await;
        }
        assert!(wait_until(|| w.desk.done().len() == 4).await);
        assert!(w.desk.there.load(Ordering::SeqCst));
        drop(socket);

        assert!(wait_until(|| !w.desk.there.load(Ordering::SeqCst)).await);
        assert_eq!(w.desk.done(), ["move 12 -3", "click left", "click right", "scroll -2"]);
    }

    #[tokio::test]
    async fn bunched_moves_are_played_at_the_pace_they_happened() {
        let w = world();
        let mut socket = touchpad(serve_as(&w, local()).await, None).await.unwrap();

        for t in (0..100).step_by(20) {
            // sent together, though they happened 20ms apart
            send(&mut socket, json!({"type": "move", "dx": 1, "dy": 0, "t": t})).await;
        }
        assert!(wait_until(|| w.desk.done().len() == 5).await);

        let played: Vec<Instant> = w.desk.done.lock().unwrap().iter().map(|(_, at)| *at).collect();
        let gaps: Vec<u128> = played.windows(2).map(|pair| (pair[1] - pair[0]).as_millis()).collect();
        assert!(gaps.iter().all(|gap| (18..=30).contains(gap)), "{gaps:?}");
    }

    #[tokio::test]
    async fn the_touchpad_needs_a_paired_device() {
        let w = world();

        assert!(touchpad(serve_as(&w, lan()).await, Some("nope")).await.is_err());
        assert!(w.desk.done().is_empty());
    }

    #[tokio::test]
    async fn the_touchpad_says_why_there_is_no_mouse() {
        use futures_util::StreamExt;
        let w = world();
        *w.desk.error.lock().unwrap() = Some(libc::EACCES);
        let mut socket = touchpad(serve_as(&w, local()).await, None).await.unwrap();

        let closed = socket.next().await.unwrap().unwrap();

        let tokio_tungstenite::tungstenite::Message::Close(Some(frame)) = closed else { panic!("{closed:?}") };
        assert_eq!((u16::from(frame.code), frame.reason.as_str()), (1011, "Can't control the mouse: Permission denied"));
    }
}
