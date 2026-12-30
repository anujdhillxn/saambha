//! Server-Sent Events: what every stream of the API answers with, and that of the status (API-18).

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::{Stream, StreamExt, unfold};
use serde_json::{Value, json};

use super::{Shared, snapshot};

/// Under the 20 seconds a client may count on.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

pub(super) type Named = (&'static str, Value);

/// The answer that sends [events] as they come, till they end or its client is gone, when they're dropped.
pub(super) fn sse(events: impl Stream<Item = Named> + Send + 'static) -> impl IntoResponse {
    Sse::new(events.map(|(name, data)| Ok::<_, Infallible>(Event::default().event(name).data(data.to_string())))).keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
}

pub(super) fn problem(why: &str) -> Named {
    ("error", json!({ "detail": why }))
}

/// GET /status's answer, now and each time it's another.
pub(super) async fn status(State(s): Shared) -> impl IntoResponse {
    let told = (s.status.subscribe(), s.open.subscribe(), s.harnesses.new_picks());
    sse(unfold((s, told, Value::Null), |(s, mut told, last)| async move {
        loop {
            // Before it's looked at, so a change meanwhile shows as one.
            told.0.mark_unchanged();
            told.1.mark_unchanged();
            told.2.mark_unchanged();
            let now = snapshot(&s);
            if now != last {
                return Some((("status", now.clone()), (s, told, now)));
            }
            tokio::select! {
                _ = told.0.changed() => {}
                _ = told.1.changed() => {}
                _ = told.2.changed() => {}
            }
        }
    }))
}

#[cfg(test)]
pub(super) mod tests {
    use axum::body::{Body, BodyDataStream};
    use axum::extract::{ConnectInfo, Request};
    use axum::http::{Method, StatusCode};
    use tower::ServiceExt;

    use super::super::tests::{local, send};
    use super::super::router;
    use super::*;
    use crate::services::fakes::{World, world};

    /// A stream of the API's events, as its client reads it.
    pub struct Events {
        body: BodyDataStream,
        read: String,
    }

    impl Events {
        pub async fn open(w: &World, method: Method, path: &str) -> Events {
            let mut request = Request::builder().method(method).uri(path).body(Body::empty()).unwrap();
            request.extensions_mut().insert(ConnectInfo(std::net::SocketAddr::new(local(), 50000)));
            let response = router(w.services.clone()).oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!((&response.headers()["content-type"], &response.headers()["cache-control"]), (&"text/event-stream".parse().unwrap(), &"no-cache".parse().unwrap()));
            Events { body: response.into_body().into_data_stream(), read: String::new() }
        }

        /// The next event's name and data: None once the stream is closed.
        pub async fn next(&mut self) -> Option<(String, Value)> {
            tokio::time::timeout(Duration::from_secs(4), async {
                loop {
                    if let Some((event, rest)) = self.read.split_once("\n\n") {
                        let field = |name: &str| event.lines().find_map(|line| line.strip_prefix(name)).map(str::trim);
                        let event = field("event:").map(|name| (name.to_string(), serde_json::from_str(field("data:").unwrap()).unwrap()));
                        self.read = rest.to_string();
                        if event.is_some() {
                            return event;
                        }
                        continue;
                    }
                    self.read += std::str::from_utf8(&self.body.next().await?.unwrap()).unwrap();
                }
            }).await.expect("an event")
        }

        pub async fn quiet(&mut self) -> bool {
            tokio::time::timeout(Duration::from_millis(200), self.body.next()).await.is_err()
        }
    }

    // API-18
    #[tokio::test]
    async fn the_status_is_sent_at_once_and_as_it_changes() {
        let w = world();
        let mut events = Events::open(&w, Method::GET, "/events").await;
        let mut status = async || {
            let (name, data) = events.next().await.unwrap();
            assert_eq!(name, "status");
            data
        };
        assert_eq!(status().await, snapshot(&w.services));

        w.services.status.set_listening(true);
        assert_eq!(status().await["listening"], true);
        // The chat opens and picks without the API.
        w.services.resume("c1");
        assert_eq!(status().await["open"], "c1");
        w.services.harnesses.switch_harness("claude", None);
        assert_eq!(status().await["new_picks"]["harness"], "claude");
        send(&w, Method::PUT, "/open", json!({ "conversation": "c2" })).await;
        let mut now = status().await;
        while now["changes"] == 0 {
            now = status().await;
        }
        assert_eq!((&now["open"], &now["changes"]), (&json!("c2"), &json!(1)));

        w.services.status.set_listening(true);
        assert!(events.quiet().await, "nothing changed");
    }

    // API-18
    #[tokio::test(start_paused = true)]
    async fn an_idle_stream_is_kept_alive_with_comments() {
        let w = world();
        let mut events = Events::open(&w, Method::GET, "/events").await;
        events.next().await;

        for _ in 0..2 {
            let comment = tokio::time::timeout(Duration::from_secs(20), events.body.next()).await.expect("a comment in time");
            assert_eq!(&comment.unwrap().unwrap()[..1], b":");
        }
    }
}
