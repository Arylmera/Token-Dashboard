use std::convert::Infallible;
use std::time::Duration;

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
};
use futures::stream::{Stream, StreamExt};
use tokio_stream::wrappers::BroadcastStream;

use crate::state::AppState;

/// `/api/stream` — server-sent events.
///
/// Wraps the AppState broadcast channel into an SSE response. axum
/// drives a 15s keep-alive ping (matches the python heartbeat cadence
/// in `server/sse.py`) so webkit2gtk doesn't drop the connection
/// (plan §R1 trip wire). Initial `hello` event is emitted on connect
/// so the client can confirm the stream is alive before any real
/// publish lands.
pub(crate) async fn stream(
    State(s): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = s.events.subscribe();
    // `scan_error` rides along on the greeting: a page that loads while
    // scanning is already broken would otherwise see nothing until the
    // next transition, which for a persistent failure never comes.
    let scan_error = s.scan_error.lock().await.clone();
    let hello = futures::stream::once(async move {
        Ok(Event::default()
            .event("hello")
            .data(serde_json::json!({ "scan_error": scan_error }).to_string()))
    });
    let live = BroadcastStream::new(rx).filter_map(|res| async move {
        match res {
            Ok(payload) => Some(Ok(Event::default()
                .event(
                    payload
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("message"),
                )
                .data(payload.to_string()))),
            // Lagged receiver — surface as a typed event so the client
            // can refetch state instead of silently missing updates.
            Err(_) => Some(Ok(Event::default().event("lagged").data("{}"))),
        }
    });
    Sse::new(hello.chain(live)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
