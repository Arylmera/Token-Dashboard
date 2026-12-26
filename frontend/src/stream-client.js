// /api/stream consumer.
//
// In the 3.x Electron build the main process held the SSE connection
// and forwarded ticks to the renderer. The Tauri shell has no main-
// process bridge — the webview talks directly to the embedded server,
// so we run the SSE loop in the page itself.
//
// Plan §R1 trip wire: webkit2gtk has a documented history of dropping
// idle SSE connections. If the first attempt produces no frames within
// 90s, or three consecutive reconnects fail, we fall back to a 15s
// polling loop. The fallback never reverts to SSE in the same page
// session — a manual reload is the recovery path. That trade-off
// avoids flapping in the wild.
const SSE_RECONNECT_BASE_MS = 1000;
const SSE_RECONNECT_MAX_MS = 5000;
const SSE_FIRST_FRAME_TIMEOUT_MS = 90_000;
const POLL_FALLBACK_MS = 15_000;
const MAX_CONSECUTIVE_FAILURES = 3;

// Returns `connect()`. Callbacks: `onHello(greeting)` on each (re)connect,
// `onEvent(payload)` per named event, `reload()` when events may have been
// missed. State lives in the closure, one stream per call.
export function createStream({ onHello, onEvent, reload }) {
  let streamSource = null;
  let hadStream = false;
  let firstFrameTimer = null;
  let consecutiveFailures = 0;
  let pollingFallbackTimer = null;

  function connectStream() {
    if (typeof EventSource !== "function") {
      activatePollingFallback("EventSource unsupported");
      return;
    }
    try {
      streamSource = new EventSource("/api/stream");
    } catch (err) {
      console.warn("SSE construct failed", err);
      scheduleReconnectOrFallback();
      return;
    }

    // First-frame watchdog: if the connection opens but never delivers
    // an event in the first 90s, treat it as a wedged connection (the
    // webkit2gtk failure mode plan §R1 calls out).
    if (firstFrameTimer) clearTimeout(firstFrameTimer);
    firstFrameTimer = setTimeout(() => {
      console.warn("SSE: no frames in first 90s, falling back to polling");
      activatePollingFallback("no-frames");
    }, SSE_FIRST_FRAME_TIMEOUT_MS);

    const cancelWatchdog = () => {
      if (firstFrameTimer) {
        clearTimeout(firstFrameTimer);
        firstFrameTimer = null;
      }
    };

    streamSource.addEventListener("hello", (ev) => {
      cancelWatchdog();
      consecutiveFailures = 0;
      // The greeting carries current scan health, so a page opening into an
      // already-broken scanner says so instead of waiting for a transition.
      try {
        onHello(JSON.parse(ev.data || "{}"));
      } catch (_) {}
      // Events published while the stream was down are gone — the bus has no
      // replay for a client that wasn't subscribed. Resync on every *re*open
      // so a dropped connection can't leave the page frozen on stale numbers.
      // Skipped on the first hello: the page's own bootstrap already ran
      // reload(), and the server scans before it serves anything.
      if (hadStream) {
        reload().catch((e) => console.warn("loadAll reconnect", e));
      }
      hadStream = true;
    });
    // Real events. Tauri shell's bus emits typed events; the EventSource
    // default `message` channel only receives events without a `type`
    // field, so we listen to specific names.
    [
      "scan_complete",
      "scan_idle",
      "remote_sync_complete",
      "scan_error",
      "budget_alert",
      "preferences",
      "plan",
      "sources",
      "tags",
      "limits_refreshed",
      "lagged",
    ].forEach(
      (name) => {
        streamSource.addEventListener(name, (ev) => {
          cancelWatchdog();
          consecutiveFailures = 0;
          let payload = null;
          try { payload = JSON.parse(ev.data || "{}"); } catch (_) {}
          if (name === "lagged") {
            // Server told us the listener fell behind — refetch everything.
            reload().catch((e) => console.warn("loadAll lagged", e));
            return;
          }
          onEvent(Object.assign({ type: name }, payload || {}));
        });
      },
    );
    streamSource.addEventListener("error", () => {
      cancelWatchdog();
      if (streamSource) {
        try { streamSource.close(); } catch (_) {}
        streamSource = null;
      }
      consecutiveFailures += 1;
      scheduleReconnectOrFallback();
    });
  }

  function scheduleReconnectOrFallback() {
    if (pollingFallbackTimer) return; // already in fallback mode
    if (consecutiveFailures >= MAX_CONSECUTIVE_FAILURES) {
      activatePollingFallback(`${consecutiveFailures} consecutive failures`);
      return;
    }
    const delay = Math.min(
      SSE_RECONNECT_BASE_MS * Math.pow(2, consecutiveFailures - 1),
      SSE_RECONNECT_MAX_MS,
    );
    setTimeout(connectStream, delay);
  }

  function activatePollingFallback(reason) {
    if (pollingFallbackTimer) return;
    console.warn(`SSE polling fallback active (${reason})`);
    if (streamSource) {
      try { streamSource.close(); } catch (_) {}
      streamSource = null;
    }
    pollingFallbackTimer = setInterval(() => {
      reload().catch((e) => console.warn("polling loadAll", e));
    }, POLL_FALLBACK_MS);
  }

  return connectStream;
}
