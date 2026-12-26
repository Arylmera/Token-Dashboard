//! Integration tests for the cli endpoints.
//!
//! Each test seeds a temp DB via the core scanner, builds the axum
//! `app()` Router, and exercises each handler with `tower::ServiceExt::oneshot`
//! — no port binding, no real HTTP. The body is read with
//! `http-body-util::BodyExt::collect`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::ServiceExt;

use token_dashboard_cli::{app, AppState};
use token_dashboard_core::{init_db, scan_dir, Pricing};

struct Fixture {
    _tmp: TempDir,
    state: AppState,
    proj_root: PathBuf,
    proj_dir: PathBuf,
}

fn setup_with_jsonl(records: &[Value]) -> Fixture {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("t.db");
    let proj_root = tmp.path().join("projects");
    let proj_dir = proj_root.join("C--work-sample");
    fs::create_dir_all(&proj_dir).unwrap();
    init_db(&db).unwrap();

    let path: PathBuf = proj_dir.join("s1.jsonl");
    let mut f = fs::File::create(&path).unwrap();
    for r in records {
        writeln!(f, "{}", serde_json::to_string(r).unwrap()).unwrap();
    }
    drop(f);
    scan_dir(&proj_root, &db).unwrap();

    Fixture {
        _tmp: tmp,
        state: AppState::new(db, Pricing::embedded(), proj_root.clone()),
        proj_root,
        proj_dir,
    }
}

async fn get_json(state: &AppState, path: &str) -> (StatusCode, Value) {
    let resp = app(state.clone())
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

async fn post_bytes(
    state: &AppState,
    path: &str,
    body: Vec<u8>,
    extra_headers: &[(&str, &str)],
) -> (StatusCode, Vec<u8>) {
    let mut req = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/octet-stream");
    for (k, v) in extra_headers {
        req = req.header(*k, *v);
    }
    let resp = app(state.clone())
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, bytes)
}

async fn post_json(state: &AppState, path: &str, body: &Value) -> (StatusCode, Value) {
    let resp = app(state.clone())
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_string(body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

fn user(uuid: &str, ts: &str, text: &str) -> Value {
    json!({
        "type": "user", "uuid": uuid, "sessionId": "s1",
        "timestamp": ts, "isSidechain": false,
        "message": {"role": "user", "content": text}
    })
}

fn assistant(uuid: &str, ts: &str, model: &str, output: i64) -> Value {
    json!({
        "type": "assistant", "uuid": uuid, "parentUuid": "u1",
        "sessionId": "s1", "timestamp": ts, "isSidechain": false,
        "message": {
            "id": format!("msg_{uuid}"),
            "model": model,
            "content": [{"type": "text", "text": "ok"}],
            "usage": {
                "input_tokens": 10,
                "output_tokens": output,
                "cache_read_input_tokens": 5,
                "cache_creation": {
                    "ephemeral_5m_input_tokens": 1,
                    "ephemeral_1h_input_tokens": 2
                }
            }
        }
    })
}

fn assistant_with_read(uuid: &str, ts: &str, file: &str) -> Value {
    json!({
        "type": "assistant", "uuid": uuid, "parentUuid": "u1",
        "sessionId": "s1", "timestamp": ts, "isSidechain": false,
        "message": {
            "id": format!("msg_{uuid}"),
            "model": "claude-opus-4-7",
            "content": [
                {"type": "tool_use", "id": format!("tu_{uuid}"),
                 "name": "Read", "input": {"file_path": file}}
            ],
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }
    })
}

#[tokio::test]
async fn health_returns_ok() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.get("ok").and_then(|v| v.as_bool()), Some(true));
    assert!(body.get("version").and_then(|v| v.as_str()).is_some());
}

#[tokio::test]
async fn overview_aggregates_tokens() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
        assistant("a2", "2026-04-10T00:00:02Z", "claude-sonnet-4-6", 30),
    ]);
    let (status, body) = get_json(&fx.state, "/api/overview").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sessions"].as_i64(), Some(1));
    assert_eq!(body["turns"].as_i64(), Some(1)); // user message count
    assert_eq!(body["input_tokens"].as_i64(), Some(20)); // 10 + 10
    assert_eq!(body["output_tokens"].as_i64(), Some(80)); // 50 + 30
    assert_eq!(body["cache_read_tokens"].as_i64(), Some(10));
    // 50 output tokens on opus + 30 on sonnet, plus inputs and caches.
    // Just assert non-zero — exact value depends on pricing.json which
    // ships in this repo, but small drift in rates shouldn't fail tests.
    let cost = body["cost_usd"].as_f64().expect("cost_usd present");
    assert!(cost > 0.0, "expected non-zero cost, got {cost}");
}

/// Tool results and subagent prompts are `user` rows, not prompts of the user.
#[tokio::test]
async fn turns_count_typed_prompts_only() {
    let mut subagent = user("u2", "2026-04-10T00:00:02Z", "explore");
    subagent["isSidechain"] = json!(true);
    let mut result = user("u3", "2026-04-10T00:00:03Z", "");
    result["message"]["content"] =
        json!([{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]);
    let fx = setup_with_jsonl(&[user("u1", "2026-04-10T00:00:00Z", "hi"), subagent, result]);
    for (url, field) in [
        ("/api/overview", "/turns"),
        // Not hour-aligned: reads the raw rows, not the hourly table.
        ("/api/overview?since=2026-04-09T00:00:01Z", "/turns"),
        ("/api/sessions", "/0/turns"),
        ("/api/day?date=2026-04-10", "/kpis/turns"),
    ] {
        let (_, v) = get_json(&fx.state, url).await;
        assert_eq!(v.pointer(field), Some(&json!(1)), "{url}: {v}");
    }
}

#[tokio::test]
async fn overview_respects_since_until() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
        assistant("a2", "2026-04-12T00:00:00Z", "claude-opus-4-7", 100),
    ]);
    let (_, body) = get_json(&fx.state, "/api/overview?since=2026-04-11T00:00:00Z").await;
    // Only a2 falls in range; user u1 is excluded too (timestamp < since).
    assert_eq!(body["output_tokens"].as_i64(), Some(100));
}

#[tokio::test]
async fn projects_groups_by_slug() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
    ]);
    let (status, body) = get_json(&fx.state, "/api/projects").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["project_slug"].as_str(), Some("C--work-sample"));
    assert_eq!(arr[0]["sessions"].as_i64(), Some(1));
}

#[tokio::test]
async fn tools_returns_tool_use_rows() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant_with_read("a1", "2026-04-10T00:00:01Z", "foo.py"),
        assistant_with_read("a2", "2026-04-10T00:00:02Z", "bar.py"),
    ]);
    let (status, body) = get_json(&fx.state, "/api/tools").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    let read = arr
        .iter()
        .find(|r| r["tool_name"] == "Read")
        .expect("Read row");
    assert_eq!(read["calls"].as_i64(), Some(2));
}

#[tokio::test]
async fn daily_groups_by_day() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
        assistant("a2", "2026-04-11T00:00:00Z", "claude-opus-4-7", 30),
    ]);
    let (status, body) = get_json(&fx.state, "/api/daily").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["day"].as_str(), Some("2026-04-10"));
    assert_eq!(arr[1]["day"].as_str(), Some("2026-04-11"));
}

#[tokio::test]
async fn by_model_groups_by_model() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
        assistant("a2", "2026-04-10T00:00:02Z", "claude-sonnet-4-6", 30),
    ]);
    let (status, body) = get_json(&fx.state, "/api/by-model").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 2);
    let opus = arr
        .iter()
        .find(|r| r["model"] == "claude-opus-4-7")
        .unwrap();
    assert_eq!(opus["output_tokens"].as_i64(), Some(50));
}

#[tokio::test]
async fn tags_empty_for_untagged_db() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/tags").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().map(|a| a.len()), Some(0));
}

#[tokio::test]
async fn tags_summary_empty_for_untagged_db() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/tags-summary").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().map(|a| a.len()), Some(0));
}

#[tokio::test]
async fn tags_summary_aggregates_cost_and_tokens_per_tag() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 1_000),
    ]);
    let (status, _) = post_json(
        &fx.state,
        "/api/sessions/s1/tags",
        &json!({"add": ["billable-feature"], "remove": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = get_json(&fx.state, "/api/tags-summary").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 1);
    let row = &arr[0];
    assert_eq!(row["tag"].as_str(), Some("billable-feature"));
    assert_eq!(row["sessions"].as_i64(), Some(1));
    assert!(row["total_tokens"].as_i64().unwrap() > 0);
    // assistant() helper writes nonzero usage on a priced opus model, so
    // cost must compute to a positive value.
    assert!(row["cost_usd"].as_f64().unwrap() > 0.0);
    assert!(row["first_seen"].as_str().is_some());
    assert!(row["last_seen"].as_str().is_some());
}

#[tokio::test]
async fn sources_empty_for_clean_db() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/sources").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().map(|a| a.len()), Some(0));
}

fn assistant_with_tool(
    uuid: &str,
    ts: &str,
    tool: &str,
    target_field: &str,
    target: &str,
) -> Value {
    json!({
        "type": "assistant", "uuid": uuid, "parentUuid": "u1",
        "sessionId": "s1", "timestamp": ts, "isSidechain": false,
        "message": {
            "id": format!("msg_{uuid}"),
            "model": "claude-opus-4-7",
            "content": [
                {"type": "tool_use", "id": format!("tu_{uuid}"),
                 "name": tool, "input": { target_field: target }}
            ],
            "usage": {"input_tokens": 1, "output_tokens": 1}
        }
    })
}

#[tokio::test]
async fn phase_split_classifies_turns() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        // 1 plan turn (Read)
        assistant_with_tool("a1", "2026-04-10T00:00:01Z", "Read", "file_path", "x.py"),
        // 1 execute turn (Bash)
        assistant_with_tool("a2", "2026-04-10T00:00:02Z", "Bash", "command", "ls"),
        // 1 other turn (no tool)
        assistant("a3", "2026-04-10T00:00:03Z", "claude-opus-4-7", 5),
    ]);
    let (status, body) = get_json(&fx.state, "/api/phase-split").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["plan"]["turns"].as_i64(), Some(1));
    assert_eq!(body["execute"]["turns"].as_i64(), Some(1));
    assert_eq!(body["other"]["turns"].as_i64(), Some(1));
}

#[tokio::test]
async fn hourly_returns_assistant_rows() {
    // Cap at fresh data so SQLite's `datetime('now', '-N hours')` keeps
    // the row in scope.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let secs = now.as_secs() as i64;
    let ts = chrono_like_rfc3339(secs);
    let fx = setup_with_jsonl(&[
        user("u1", &ts, "hi"),
        assistant("a1", &ts, "claude-opus-4-7", 50),
    ]);
    let (status, body) = get_json(&fx.state, "/api/hourly?hours=1").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    // The endpoint reshapes into a length-N array (N = `hours` query
    // param) where index N-1 represents the current hour. A single
    // `hours=1` response holds exactly one slot.
    assert_eq!(arr.len(), 1);
    let slot = &arr[0];
    assert_eq!(slot["hour_ago"].as_i64(), Some(0));
    assert_eq!(slot["output_tokens"].as_i64(), Some(50));
    // The cost field always exists; with opus rates and 50 output
    // tokens we expect a small but non-zero number.
    assert!(slot["cost_usd"].as_f64().unwrap() > 0.0);
}

#[tokio::test]
async fn scan_endpoint_picks_up_new_jsonl() {
    let fx = setup_with_jsonl(&[]);
    // The default source would call Anthropic after a scan with new messages.
    token_dashboard_core::preferences::set_limits_source(fx.state.db_path.as_ref(), "jsonl")
        .unwrap();
    // Append a record after fixture setup; /api/scan should see it.
    let path = fx.proj_dir.join("late.jsonl");
    let mut f = fs::File::create(&path).unwrap();
    writeln!(
        f,
        "{}",
        serde_json::to_string(&assistant(
            "a1",
            "2026-04-10T00:00:00Z",
            "claude-opus-4-7",
            5
        ))
        .unwrap()
    )
    .unwrap();
    drop(f);
    let _ = &fx.proj_root; // suppress unused warning when scan test is the only consumer

    let (status, body) = get_json(&fx.state, "/api/scan").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["messages"].as_i64(), Some(1));
    assert_eq!(body["files"].as_i64(), Some(1));
}

#[tokio::test]
async fn prompts_returns_user_assistant_pairs() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "what is 2+2?"),
        // expensive_prompts pairs each user prompt with the first assistant
        // turn after it in the same session/sidechain.
        json!({
            "type": "assistant", "uuid": "a1", "parentUuid": "u1",
            "sessionId": "s1", "timestamp": "2026-04-10T00:00:01Z",
            "isSidechain": false,
            "message": {
                "id": "msg_a1", "model": "claude-opus-4-7",
                "content": [{"type": "text", "text": "4"}],
                "usage": {"input_tokens": 100, "output_tokens": 5}
            }
        }),
    ]);
    let (status, body) = get_json(&fx.state, "/api/prompts").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["user_uuid"].as_str(), Some("u1"));
    assert_eq!(arr[0]["assistant_uuid"].as_str(), Some("a1"));
    assert_eq!(arr[0]["billable_tokens"].as_i64(), Some(105));
    assert_eq!(arr[0]["prompt_text"].as_str(), Some("what is 2+2?"));
}

#[tokio::test]
async fn prompts_pair_through_attachment_chain() {
    // Recent Claude Code sessions interleave attachment messages between the
    // user prompt and the assistant reply, so `assistant.parent_uuid` no longer
    // points at the user's uuid. The pairing must fall back to timestamp order
    // within the same session/sidechain.
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "summarize this file"),
        json!({
            "type": "attachment", "uuid": "att1", "parentUuid": "u1",
            "sessionId": "s1", "timestamp": "2026-04-10T00:00:00.500Z",
            "isSidechain": false
        }),
        json!({
            "type": "assistant", "uuid": "a1", "parentUuid": "att1",
            "sessionId": "s1", "timestamp": "2026-04-10T00:00:01Z",
            "isSidechain": false,
            "message": {
                "id": "msg_a1", "model": "claude-opus-4-7",
                "content": [{"type": "text", "text": "ok"}],
                "usage": {"input_tokens": 200, "output_tokens": 10}
            }
        }),
    ]);
    let (status, body) = get_json(&fx.state, "/api/prompts").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(
        arr.len(),
        1,
        "user must still pair with assistant despite attachment"
    );
    assert_eq!(arr[0]["user_uuid"].as_str(), Some("u1"));
    assert_eq!(arr[0]["assistant_uuid"].as_str(), Some("a1"));
    assert_eq!(arr[0]["billable_tokens"].as_i64(), Some(210));
}

#[tokio::test]
async fn skills_counts_skill_tool_use() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant_with_tool(
            "a1",
            "2026-04-10T00:00:01Z",
            "Skill",
            "skill",
            "test-driven-development",
        ),
        assistant_with_tool(
            "a2",
            "2026-04-10T00:00:02Z",
            "Skill",
            "skill",
            "test-driven-development",
        ),
        assistant_with_tool(
            "a3",
            "2026-04-10T00:00:03Z",
            "Skill",
            "skill",
            "brainstorming",
        ),
    ]);
    let (status, body) = get_json(&fx.state, "/api/skills").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 2);
    let tdd = arr
        .iter()
        .find(|r| r["skill"] == "test-driven-development")
        .unwrap();
    assert_eq!(tdd["invocations"].as_i64(), Some(2));
}

#[tokio::test]
async fn plan_defaults_to_api() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/plan").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["plan"].as_str(), Some("api"));
}

#[tokio::test]
async fn sessions_list_returns_recent() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
    ]);
    let (status, body) = get_json(&fx.state, "/api/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["session_id"].as_str(), Some("s1"));
    assert_eq!(arr[0]["turns"].as_i64(), Some(1));
    assert_eq!(arr[0]["model"].as_str(), Some("claude-opus-4-7"));
    // Cost is non-zero because the assistant turn used opus pricing.
    assert!(arr[0]["cost_usd"].as_f64().unwrap() > 0.0);
    assert_eq!(arr[0]["tags"].as_array().map(|a| a.len()), Some(0));
}

#[tokio::test]
async fn session_returns_turns_in_order() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 5),
        assistant("a2", "2026-04-10T00:00:02Z", "claude-opus-4-7", 7),
    ]);
    let (status, body) = get_json(&fx.state, "/api/sessions/s1").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0]["uuid"].as_str(), Some("u1"));
    assert_eq!(arr[1]["uuid"].as_str(), Some("a1"));
    assert_eq!(arr[2]["uuid"].as_str(), Some("a2"));
    assert_eq!(arr[0]["type"].as_str(), Some("user"));
}

#[tokio::test]
async fn post_plan_persists() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = post_json(&fx.state, "/api/plan", &json!({"plan": "max"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"].as_bool(), Some(true));

    let (_, after) = get_json(&fx.state, "/api/plan").await;
    assert_eq!(after["plan"].as_str(), Some("max"));
}

#[tokio::test]
async fn post_tips_dismiss_writes_row() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = post_json(&fx.state, "/api/tips/dismiss", &json!({"key": "tip_x"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"].as_bool(), Some(true));

    let conn = rusqlite::Connection::open(fx.state.db_path.as_path()).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM dismissed_tips WHERE tip_key='tip_x'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn preferences_get_defaults() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/preferences").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["badge_metric"].as_str(), Some("tokens"));
    assert_eq!(body["badge_window_mode"].as_str(), Some("remaining"));
    assert_eq!(body["badge_dock_enabled"].as_bool(), Some(true));
    assert_eq!(body["limits_enabled"].as_bool(), Some(false));
    assert_eq!(body["power_level"].as_i64(), Some(1));
    assert_eq!(body["glass_enabled"].as_bool(), Some(false));
    assert_eq!(body["glass_opacity"].as_i64(), Some(25));
}

#[tokio::test]
async fn preferences_post_round_trip() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = post_json(
        &fx.state,
        "/api/preferences",
        &json!({"badge_metric": "cost", "glass_opacity": 60, "limits_enabled": true, "power_level": 4}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["badge_metric"].as_str(), Some("cost"));
    assert_eq!(body["glass_opacity"].as_i64(), Some(60));
    assert_eq!(body["limits_enabled"].as_bool(), Some(true));
    assert_eq!(body["power_level"].as_i64(), Some(4));

    let (_, after) = get_json(&fx.state, "/api/preferences").await;
    assert_eq!(after["badge_metric"].as_str(), Some("cost"));
    assert_eq!(after["glass_opacity"].as_i64(), Some(60));
    assert_eq!(after["limits_enabled"].as_bool(), Some(true));
    assert_eq!(after["power_level"].as_i64(), Some(4));
}

#[tokio::test]
async fn preferences_keep_the_vault_path_until_it_is_cleared() {
    let fx = setup_with_jsonl(&[]);
    for (sent, kept) in [("D:\\notes", json!("D:\\notes")), ("", json!(null))] {
        post_json(&fx.state, "/api/preferences", &json!({"vault_path": sent})).await;
        // Another change leaves it alone.
        post_json(&fx.state, "/api/preferences", &json!({"theme": "dim"})).await;
        let (_, after) = get_json(&fx.state, "/api/preferences").await;
        assert_eq!(after["vault_path"], kept);
    }
}

#[tokio::test]
async fn preferences_widget_open_round_trip() {
    let fx = setup_with_jsonl(&[]);
    // Default is false.
    let (_, body) = get_json(&fx.state, "/api/preferences").await;
    assert_eq!(body["widget_open"].as_bool(), Some(false));

    let (status, posted) =
        post_json(&fx.state, "/api/preferences", &json!({"widget_open": true})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(posted["widget_open"].as_bool(), Some(true));

    let (_, after) = get_json(&fx.state, "/api/preferences").await;
    assert_eq!(after["widget_open"].as_bool(), Some(true));

    // Toggle back off.
    let (_, _) = post_json(
        &fx.state,
        "/api/preferences",
        &json!({"widget_open": false}),
    )
    .await;
    let (_, after_off) = get_json(&fx.state, "/api/preferences").await;
    assert_eq!(after_off["widget_open"].as_bool(), Some(false));
}

#[tokio::test]
async fn budget_round_trip() {
    let fx = setup_with_jsonl(&[]);
    let (_, body) = post_json(
        &fx.state,
        "/api/budget",
        &json!({"daily": 5.0, "weekly": 35.0}),
    )
    .await;
    assert_eq!(body["daily"].as_f64(), Some(5.0));

    let (_, get_body) = get_json(&fx.state, "/api/budget").await;
    assert_eq!(get_body["daily"].as_f64(), Some(5.0));
    assert_eq!(get_body["weekly"].as_f64(), Some(35.0));
    assert!(get_body["monthly"].is_null());
    assert_eq!(
        get_body["windows"],
        json!({
            "daily": {"cap_usd": 5.0, "used_usd": 0.0, "projected_usd": 0.0, "status": "ok"},
            "weekly": {"cap_usd": 35.0, "used_usd": 0.0, "projected_usd": 0.0, "status": "ok"},
            "monthly": null,
        })
    );
    post_json(&fx.state, "/api/plan", &json!({"plan": "max"})).await;
    let (_, subscription) = get_json(&fx.state, "/api/budget").await;
    assert!(subscription["windows"]["daily"].is_null());

    // Setting a budget to 0 clears it.
    let (_, _) = post_json(&fx.state, "/api/budget", &json!({"daily": 0})).await;
    let (_, after) = get_json(&fx.state, "/api/budget").await;
    assert!(after["daily"].is_null());

    // The settings card sends null for an emptied field; an absent field stays.
    post_json(&fx.state, "/api/budget", &json!({"daily": 7.5})).await;
    post_json(&fx.state, "/api/budget", &json!({"weekly": null})).await;
    let (_, after) = get_json(&fx.state, "/api/budget").await;
    assert!(after["weekly"].is_null(), "{after}");
    assert_eq!(after["daily"].as_f64(), Some(7.5));
}

/// Insert a synthetic attached_sources row directly so toggle/delete
/// have something to act on. Skips the on-disk file (the python add
/// flow validates SQLite magic bytes and writes the blob; that path is
/// deferred to a later commit).
fn insert_synthetic_source(state: &AppState, name: &str) {
    let conn = rusqlite::Connection::open(state.db_path.as_path()).unwrap();
    conn.execute(
        "INSERT INTO attached_sources (name, path, enabled, added_at, size_bytes) \
         VALUES (?, ?, 1, 0, 0)",
        rusqlite::params![name, format!("/nonexistent/{name}.db")],
    )
    .unwrap();
}

/// Build a minimal SQLite file with a `messages` table — enough for
/// `add_source`/`import.db` to accept it.
fn make_synthetic_db() -> Vec<u8> {
    let tmp = TempDir::new().unwrap();
    let p = tmp.path().join("synth.db");
    let conn = rusqlite::Connection::open(&p).unwrap();
    conn.execute(
        "CREATE TABLE messages (uuid TEXT PRIMARY KEY, type TEXT, session_id TEXT, \
         project_slug TEXT, timestamp TEXT, input_tokens INTEGER, output_tokens INTEGER, \
         cache_read_tokens INTEGER, cache_create_5m_tokens INTEGER, \
         cache_create_1h_tokens INTEGER)",
        [],
    )
    .unwrap();
    conn.execute(
        "CREATE TABLE tool_calls (id INTEGER PRIMARY KEY AUTOINCREMENT, \
         message_uuid TEXT, session_id TEXT, project_slug TEXT, tool_name TEXT, \
         target TEXT, use_id TEXT, result_tokens INTEGER, is_error INTEGER, timestamp TEXT)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (uuid, type, session_id, project_slug, timestamp, \
         input_tokens, output_tokens, cache_read_tokens, cache_create_5m_tokens, \
         cache_create_1h_tokens) VALUES \
         ('imp-1', 'assistant', 'imp-s', 'imp-proj', '2026-04-10T00:00:00Z', 1, 1, 0, 0, 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tool_calls (message_uuid, session_id, project_slug, tool_name, \
         target, use_id, result_tokens, is_error, timestamp) VALUES \
         ('imp-1', 'imp-s', 'imp-proj', 'Read', '/x.rs', 'u1', 0, 0, '2026-04-10T00:00:00Z')",
        [],
    )
    .unwrap();
    drop(conn);
    std::fs::read(&p).unwrap()
}

#[tokio::test]
async fn sources_add_rejects_non_sqlite() {
    let fx = setup_with_jsonl(&[]);
    let (status, _) = post_bytes(&fx.state, "/api/sources/add", b"not-a-db".to_vec(), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sources_add_round_trip() {
    let fx = setup_with_jsonl(&[]);
    let blob = make_synthetic_db();
    let (status, body) = post_bytes(
        &fx.state,
        "/api/sources/add",
        blob,
        &[("X-Source-Filename", "myexport.db")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "got status {:?}", status);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["enabled"].as_bool(), Some(true));
    assert!(v["name"].as_str().unwrap().contains("myexport"));
}

#[tokio::test]
async fn import_db_merges_messages() {
    let fx = setup_with_jsonl(&[]);
    let blob = make_synthetic_db();
    let (status, body) = post_bytes(&fx.state, "/api/import.db", blob, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"].as_bool(), Some(true));
    assert_eq!(v["messages_added"].as_i64(), Some(1));
    assert_eq!(v["tool_calls_imported"].as_i64(), Some(1));

    // Re-import: same row, dedup via uuid PK → nothing added, and the
    // existing tool_call row is left in place (no delete-then-reinsert).
    let blob = make_synthetic_db();
    let (_, body2) = post_bytes(&fx.state, "/api/import.db", blob, &[]).await;
    let v2: Value = serde_json::from_slice(&body2).unwrap();
    assert_eq!(v2["messages_added"].as_i64(), Some(0));
    assert_eq!(v2["tool_calls_imported"].as_i64(), Some(0));

    // Verify exactly one tool_call row exists locally — the re-import did
    // not duplicate it and did not wipe the original.
    let conn = rusqlite::Connection::open(fx.state.db_path.as_ref()).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tool_calls WHERE message_uuid = 'imp-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
}

/// Two exports of one machine, before and after the last line of an answer: the
/// answer counts once with its last figures, in both orders of import.
#[tokio::test]
async fn import_db_counts_an_answer_once() {
    let export = |rows: &str| {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("export.db");
        token_dashboard_core::init_db(&p).unwrap();
        let c = rusqlite::Connection::open(&p).unwrap();
        c.execute_batch(rows).unwrap();
        c.execute_batch("PRAGMA journal_mode=DELETE").unwrap();
        drop(c);
        std::fs::read(&p).unwrap()
    };
    const MSG: &str = "INSERT INTO messages (uuid, session_id, project_slug, type, timestamp, \
                       model, message_id, output_tokens) VALUES ";
    const TOOL: &str =
        "INSERT INTO tool_calls (message_uuid, session_id, project_slug, tool_name, \
                        target, use_id, timestamp) VALUES ";
    let first = export(&format!(
        "{MSG} ('l1','s','p','assistant','2026-04-10T00:00:01Z','claude-opus-4-7','m',10), \
               ('x','s','p','assistant','2026-04-10T00:00:09Z','claude-opus-4-7','other',1); \
         {TOOL} ('l1','s','p','Read','a.rs','t1','2026-04-10T00:00:01Z')"
    ));
    let last = export(&format!(
        "{MSG} ('l2','s','p','assistant','2026-04-10T00:00:02Z','claude-opus-4-7','m',50); \
         {TOOL} ('l2','s','p','Read','a.rs','t1','2026-04-10T00:00:01Z'), \
                ('l2','s','p','Bash','ls','t2','2026-04-10T00:00:02Z')"
    ));
    for order in [[&first, &last, &first], [&last, &first, &last]] {
        let fx = setup_with_jsonl(&[]);
        let mut added = Vec::new();
        for blob in order {
            let (status, body) = post_bytes(&fx.state, "/api/import.db", blob.clone(), &[]).await;
            assert_eq!(status, StatusCode::OK);
            let v: Value = serde_json::from_slice(&body).unwrap();
            added.push(v["messages_added"].as_i64().unwrap());
        }
        assert_eq!(added[2], 0, "a second import adds nothing: {added:?}");
        let c = rusqlite::Connection::open(fx.state.db_path.as_ref()).unwrap();
        let (n, tokens, tools, on_last): (i64, i64, i64, i64) = c
            .query_row(
                "SELECT COUNT(*), SUM(output_tokens), (SELECT COUNT(*) FROM tool_calls), \
                        (SELECT COUNT(*) FROM tool_calls WHERE message_uuid = 'l2') FROM messages",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!((n, tokens, tools, on_last), (2, 51, 2, 2));
        // The session page reads the calls from this column.
        let listed: String = c
            .query_row(
                "SELECT tool_calls_json FROM messages WHERE uuid = 'l2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            listed.contains("Read") && listed.contains("Bash"),
            "{listed}"
        );
        let hourly: i64 = c
            .query_row("SELECT SUM(output_tokens) FROM usage_hourly", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(hourly, 51);
    }
}

#[tokio::test]
async fn import_db_rejects_non_sqlite() {
    let fx = setup_with_jsonl(&[]);
    let (status, _) = post_bytes(&fx.state, "/api/import.db", b"garbage".to_vec(), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn export_csv_returns_valid_csv() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
    ]);

    let resp = app(fx.state.clone())
        .oneshot(
            Request::builder()
                .uri("/api/export.csv")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "text/csv; charset=utf-8"
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body = std::str::from_utf8(&bytes).unwrap();
    let lines: Vec<&str> = body.lines().collect();
    assert!(
        lines[0].starts_with("session_id,project_slug,project_name,started,ended,turns,tokens,cost_usd,model,tags,first_prompt"),
        "header: {:?}",
        lines[0]
    );
    // One data row for s1.
    assert_eq!(lines.len(), 2);
    assert!(lines[1].starts_with("s1,C--work-sample,"));
}

#[tokio::test]
async fn export_json_returns_session_rows() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hello world"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
    ]);

    let resp = app(fx.state.clone())
        .oneshot(
            Request::builder()
                .uri("/api/export.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "application/json; charset=utf-8"
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let rows = body.as_array().expect("array");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["session_id"].as_str(), Some("s1"));
    assert_eq!(rows[0]["project_slug"].as_str(), Some("C--work-sample"));
    assert!(rows[0]["cost_usd"].is_number());
    assert_eq!(rows[0]["first_prompt"].as_str(), Some("hello world"));
}

#[tokio::test]
async fn prompts_fts_search_filters_by_query() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "rewrite the auth middleware"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 50),
        user("u2", "2026-04-10T00:01:00Z", "fix the date picker bug"),
        assistant("a2", "2026-04-10T00:01:01Z", "claude-opus-4-7", 50),
    ]);

    let (status, body) = get_json(&fx.state, "/api/prompts?q=auth&sort=recent").await;
    assert_eq!(status, StatusCode::OK);
    let rows = body.as_array().expect("array");
    assert_eq!(
        rows.len(),
        1,
        "FTS should narrow to the one matching prompt"
    );
    assert_eq!(rows[0]["user_uuid"].as_str(), Some("u1"));

    // No filter → both prompts come back.
    let (_, body_all) = get_json(&fx.state, "/api/prompts?sort=recent").await;
    assert_eq!(body_all.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn export_db_serves_sqlite_blob() {
    let fx = setup_with_jsonl(&[]);
    let resp = app(fx.state.clone())
        .oneshot(
            Request::builder()
                .uri("/api/export.db")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "application/x-sqlite3"
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(
        bytes.starts_with(b"SQLite format 3\0"),
        "must be SQLite blob"
    );
    assert!(bytes.len() > 16);
}

#[tokio::test]
async fn pricing_round_trip() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/pricing").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["defaults"]["claude-opus-4-7"].is_object());
    assert_eq!(body["overrides"].as_object().map(|m| m.len()), Some(0));

    let (set_status, set_body) = post_json(
        &fx.state,
        "/api/pricing/claude-opus-4-7",
        &json!({"input": 4.5}),
    )
    .await;
    assert_eq!(set_status, StatusCode::OK);
    assert_eq!(
        set_body["overrides"]["claude-opus-4-7"]["input"].as_f64(),
        Some(4.5)
    );
    // Effective rates reflect the override.
    assert_eq!(
        set_body["effective"]["claude-opus-4-7"]["input"].as_f64(),
        Some(4.5)
    );

    let (_, cleared) = post_json(&fx.state, "/api/pricing/claude-opus-4-7/clear", &json!({})).await;
    assert!(cleared["overrides"]
        .as_object()
        .map(|m| !m.contains_key("claude-opus-4-7"))
        .unwrap_or(false));
}

/// An edited price must reach every report that shows a cost.
#[tokio::test]
async fn pricing_override_changes_every_cost() {
    let now = chrono_like_rfc3339(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    );
    let mut answer = assistant_with_tool("a1", &now, "Edit", "file_path", "a.rs");
    answer["message"]["usage"] = json!({"input_tokens": 0, "output_tokens": 1_000_000});
    let fx = setup_with_jsonl(&[user("u1", "2026-01-01T00:00:00Z", "hi"), answer]);
    post_json(
        &fx.state,
        "/api/sessions/s1/tags",
        &json!({"add": ["t"], "remove": []}),
    )
    .await;
    let day = &now[..10];
    let day_url = format!("/api/day?date={day}");
    let reports = [
        ("/api/overview", "/cost_usd"),
        ("/api/daily", "/1/cost_usd"),
        ("/api/projects", "/0/cost_usd"),
        ("/api/by-model", "/0/cost_usd"),
        ("/api/hourly?hours=24", "/23/cost_usd"),
        ("/api/sessions", "/0/cost_usd"),
        ("/api/prompts", "/0/estimated_cost_usd"),
        ("/api/tags-summary", "/0/cost_usd"),
        ("/api/phase-split", "/execute/cost_usd"),
        ("/api/tool-costs", "/total_cost_usd"),
        ("/api/model_efficiency", "/0/cost_usd"),
        ("/api/burn-rate", "/mtd_cost_usd"),
        ("/api/budget-alerts", "/mtd_cost_usd"),
        ("/api/budget/history?months=1", "/0/total_cost_usd"),
        ("/api/budget/projects", "/0/mtd_cost_usd"),
        (day_url.as_str(), "/by_model/0/cost"),
        ("/api/export.json", "/0/cost_usd"),
    ];
    let mut before = Vec::new();
    for (url, field) in reports {
        let (_, v) = get_json(&fx.state, url).await;
        let cost = v.pointer(field).and_then(Value::as_f64);
        before.push(cost.unwrap_or_else(|| panic!("{url} {field}: {v}")));
    }
    let (_, prices) = get_json(&fx.state, "/api/pricing").await;
    let output = prices["defaults"]["claude-opus-4-7"]["output"]
        .as_f64()
        .unwrap();
    let body = json!({"output": output * 10.0});
    let (status, _) = post_json(&fx.state, "/api/pricing/claude-opus-4-7", &body).await;
    assert_eq!(status, StatusCode::OK);
    let mut stale = Vec::new();
    for ((url, field), old) in reports.into_iter().zip(before) {
        let (_, v) = get_json(&fx.state, url).await;
        let new = v.pointer(field).and_then(Value::as_f64).unwrap();
        if old <= 0.0 || (new / old - 10.0).abs() > 0.01 {
            stale.push(format!("{url}: {old} -> {new}"));
        }
    }
    assert!(stale.is_empty(), "{stale:#?}");
}

#[tokio::test]
async fn pricing_unknown_model_404() {
    let fx = setup_with_jsonl(&[]);
    let (status, _) = post_json(&fx.state, "/api/pricing/gpt-9001", &json!({"input": 1.0})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pricing_negative_value_400() {
    let fx = setup_with_jsonl(&[]);
    let (status, _) = post_json(
        &fx.state,
        "/api/pricing/claude-opus-4-7",
        &json!({"input": -1.0}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sources_toggle_round_trip() {
    let fx = setup_with_jsonl(&[]);
    insert_synthetic_source(&fx.state, "extra.db");

    let (status, body) = post_json(
        &fx.state,
        "/api/sources/extra.db/toggle",
        &json!({"enabled": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["enabled"].as_bool(), Some(false));

    let (_, after) = get_json(&fx.state, "/api/sources").await;
    let arr = after.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["enabled"].as_bool(), Some(false));
}

#[tokio::test]
async fn sources_toggle_404_for_unknown_source() {
    let fx = setup_with_jsonl(&[]);
    let (status, _) = post_json(
        &fx.state,
        "/api/sources/missing.db/toggle",
        &json!({"enabled": true}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sources_delete_removes_row() {
    let fx = setup_with_jsonl(&[]);
    insert_synthetic_source(&fx.state, "doomed.db");

    let (status, body) = post_json(&fx.state, "/api/sources/doomed.db/delete", &json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"].as_bool(), Some(true));

    let (_, after) = get_json(&fx.state, "/api/sources").await;
    assert_eq!(after.as_array().map(|a| a.len()), Some(0));
}

#[tokio::test]
async fn limits_get_returns_defaults() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/limits").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["enabled"].as_bool(), Some(false));
    assert!(body["last_sync_at"].is_null());
}

#[tokio::test]
async fn post_session_tags_round_trip() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "hi"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 5),
    ]);
    let (status, body) = post_json(
        &fx.state,
        "/api/sessions/s1/tags",
        &json!({"add": ["bug", "investigate"], "remove": []}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["added"].as_array().unwrap().len(), 2);
    assert_eq!(body["tags"].as_array().unwrap().len(), 2);

    // Remove one tag; verify the response reflects the new tag set.
    let (_, body2) = post_json(
        &fx.state,
        "/api/sessions/s1/tags",
        &json!({"add": [], "remove": ["bug"]}),
    )
    .await;
    let tags: Vec<&str> = body2["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(tags, vec!["investigate"]);
}

/// Format Unix seconds as the ISO8601 shape Claude Code writes
/// (UTC + trailing Z). Avoids pulling in the chrono crate just for tests.
fn chrono_like_rfc3339(secs: i64) -> String {
    let days_from_epoch = secs / 86_400;
    let seconds_today = secs - days_from_epoch * 86_400;
    let h = seconds_today / 3600;
    let m = (seconds_today % 3600) / 60;
    let s = seconds_today % 60;
    let (y, mo, d) = days_to_ymd(days_from_epoch);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

fn days_to_ymd(mut days: i64) -> (i64, i64, i64) {
    days += 719_468; // shift epoch to 0000-03-01
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

#[tokio::test]
async fn daily_includes_cost_usd() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-05-25T00:00:00Z", "hi"),
        assistant("a1", "2026-05-25T00:00:01Z", "claude-opus-4-7", 50),
    ]);
    let (status, body) = get_json(&fx.state, "/api/daily").await;
    assert_eq!(status, StatusCode::OK);
    let arr = body.as_array().expect("array");
    assert!(!arr.is_empty());
    let cost = arr[0]["cost_usd"].as_f64().expect("cost_usd present");
    assert!(cost >= 0.0, "expected non-negative cost, got {cost}");
}

#[tokio::test]
async fn day_endpoint_returns_bundled_shape() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-05-25T00:00:00Z", "hi"),
        assistant("a1", "2026-05-25T08:00:01Z", "claude-opus-4-7", 50),
        assistant("a2", "2026-05-25T09:00:02Z", "claude-sonnet-4-6", 30),
    ]);
    let (status, body) = get_json(&fx.state, "/api/day?date=2026-05-25").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["date"].as_str(), Some("2026-05-25"));
    assert!(body["kpis"]["cost_usd"].as_f64().is_some());
    assert!(body["kpis"]["sessions"].as_i64().is_some());
    assert_eq!(body["hourly"].as_array().expect("hourly array").len(), 24);
    assert!(body["sessions"].is_array());
    assert!(body["by_project"].is_array());
    assert!(body["by_model"].is_array());
    // Fixture seeds billable assistant messages, so cost folding must produce
    // a positive value and at least one model row.
    let cost = body["kpis"]["cost_usd"].as_f64().expect("cost_usd present");
    assert!(cost > 0.0, "expected positive cost, got {cost}");
    assert!(
        !body["by_model"]
            .as_array()
            .expect("by_model array")
            .is_empty(),
        "expected non-empty by_model"
    );
}

#[tokio::test]
async fn day_endpoint_empty_day_is_ok_and_zeroed() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/day?date=2099-01-01").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["kpis"]["cost_usd"].as_f64(), Some(0.0));
    assert_eq!(body["kpis"]["sessions"].as_i64(), Some(0));
    assert_eq!(body["hourly"].as_array().expect("hourly array").len(), 24);
    assert!(body["sessions"]
        .as_array()
        .expect("sessions array")
        .is_empty());
}

/// Enabling "share this machine" without a token must fail *and* leave
/// the preference off. A stored `enabled=true` with no listener would
/// show the Settings card as sharing when nothing is bound.
#[tokio::test]
async fn sync_host_enable_without_token_rolls_back() {
    let fx = setup_with_jsonl(&[]);
    let (status, body) = get_json(&fx.state, "/api/sync/host").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["enabled"], json!(false));
    assert_eq!(body["listening"], json!(false));

    let (status, _) = post_json(
        &fx.state,
        "/api/sync/host",
        &json!({"enabled": true, "port": 8099}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "token is mandatory");

    let (_, body) = get_json(&fx.state, "/api/sync/host").await;
    assert_eq!(body["enabled"], json!(false), "toggle must roll back");
    assert_eq!(body["port"], json!(8099), "port edit still persists");
}

#[tokio::test]
async fn day_endpoint_rejects_bad_date() {
    let fx = setup_with_jsonl(&[]);
    let (status, _body) = get_json(&fx.state, "/api/day?date=nope").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // 10 chars but malformed (slashes, not dashes) must now be rejected too.
    let (status, _body) = get_json(&fx.state, "/api/day?date=2026/05/25").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// A session that switched models costs the sum over its models and is
/// labelled with the one that billed the most tokens — in the list and in
/// the export alike.
#[tokio::test]
async fn session_cost_and_model_cover_every_model_used() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "go"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 100),
        assistant("a2", "2026-04-10T00:00:02Z", "claude-haiku-4-5", 4_000),
        assistant("a3", "2026-04-10T00:00:03Z", "claude-haiku-4-5", 4_000),
        assistant("a4", "2026-04-10T00:00:04Z", "claude-sonnet-4-6", 7_000),
    ]);
    let (_, models) = get_json(&fx.state, "/api/by-model").await;
    let expected: f64 = models
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["cost_usd"].as_f64().unwrap())
        .sum();
    assert!(expected > 0.0);

    for path in ["/api/sessions", "/api/export.json"] {
        let (status, body) = get_json(&fx.state, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        let row = &body.as_array().unwrap()[0];
        assert_eq!(row["model"], "claude-haiku-4-5", "{path}");
        let cost = row["cost_usd"].as_f64().unwrap();
        // by-model rounds each row to four decimals.
        assert!((cost - expected).abs() < 5e-4, "{path}: {cost} {expected}");
    }
}

/// `cost_estimated` marks a session as soon as one of its models has no
/// published price of its own.
#[tokio::test]
async fn session_cost_is_flagged_when_one_model_is_unlisted() {
    for (second, estimated) in [("claude-opus-9-9", true), ("claude-haiku-4-5", false)] {
        let fx = setup_with_jsonl(&[
            user("u1", "2026-04-10T00:00:00Z", "go"),
            assistant("a1", "2026-04-10T00:00:01Z", second, 100),
            assistant("a2", "2026-04-10T00:00:02Z", "claude-opus-4-7", 100),
        ]);
        let (_, body) = get_json(&fx.state, "/api/sessions").await;
        assert_eq!(body[0]["cost_estimated"], estimated, "{second}: {body}");
    }
}

/// One stream event per stored key, in a fixed order. The two reset times are
/// stored and echoed without an event.
#[tokio::test]
async fn preferences_publish_one_event_per_key() {
    let fx = setup_with_jsonl(&[]);
    let mut events = fx.state.events.subscribe();
    let (status, body) = post_json(
        &fx.state,
        "/api/preferences",
        &json!({
            "limits_5h_cap_override": null,
            "theme": "dim",
            "limits_weekly_reset_at": null,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for key in ["theme", "limits_5h_cap_override", "limits_weekly_reset_at"] {
        assert!(body.get(key).is_some(), "response lost `{key}`: {body}");
    }
    let mut seen = Vec::new();
    while let Ok(e) = events.try_recv() {
        assert_eq!(e["type"], "preferences");
        seen.push(e.clone());
    }
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen[0].to_string().contains("theme"), "{seen:?}");
    assert!(
        seen[1].to_string().contains("limits_5h_cap_override"),
        "{seen:?}"
    );
}

/// Report routes no other test calls: each answers 200 with the fields its
/// view reads.
#[tokio::test]
async fn report_routes_keep_their_shape() {
    let fx = setup_with_jsonl(&[
        user("u1", "2026-04-10T00:00:00Z", "go"),
        assistant("a1", "2026-04-10T00:00:01Z", "claude-opus-4-7", 100),
    ]);
    for (path, keys) in [
        ("/api/tool-costs", &["days", "tools"][..]),
        ("/api/cache-stats", &["days"]),
        (
            "/api/burn-rate",
            &["window_days", "avg_daily_cost_usd", "mtd_cost_usd", "plan"],
        ),
        (
            "/api/budget-alerts",
            &["thresholds", "muted", "newly_crossed", "month"],
        ),
        (
            "/api/budget-alerts/config",
            &["thresholds", "muted", "state"],
        ),
        ("/api/openapi.json", &["openapi", "paths"]),
    ] {
        let (status, body) = get_json(&fx.state, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        for k in keys {
            assert!(body.get(k).is_some(), "{path} lost `{k}`: {body}");
        }
    }
    for path in [
        "/api/verbosity",
        "/api/anomalies",
        "/api/model_efficiency",
        "/api/activity",
        "/api/tips",
        "/api/loops",
        "/api/budget/projects",
        "/api/budget/history",
        "/api/remote-sources",
        "/api/cache-stats/sessions?date=2026-04-10",
    ] {
        let (status, body) = get_json(&fx.state, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(body.is_array(), "{path} is no longer a list: {body}");
    }
}

#[tokio::test]
async fn sessions_order_by_cost_ranks_before_the_limit() {
    let mut records = Vec::new();
    // The most expensive session is the oldest one.
    for (i, output) in [90_000, 10, 50_000, 10, 20].into_iter().enumerate() {
        let mut r = assistant(
            &format!("a{i}"),
            &format!("2026-04-1{i}T00:00:00Z"),
            "claude-opus-4-7",
            output,
        );
        r["sessionId"] = json!(format!("s{i}"));
        records.push(r);
    }
    let fx = setup_with_jsonl(&records);
    let ids = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s["session_id"].as_str().unwrap().to_string())
            .collect()
    };
    let (status, top) = get_json(&fx.state, "/api/sessions?order=cost&limit=4").await;
    assert_eq!(status, StatusCode::OK);
    // Equal costs keep the recent one first.
    assert_eq!(ids(&top), ["s0", "s2", "s4", "s3"]);
    let (_, recent) = get_json(&fx.state, "/api/sessions?limit=2").await;
    assert_eq!(ids(&recent), ["s4", "s3"]);
}

#[tokio::test]
async fn uploads_over_two_megabytes_reach_the_database_routes_only() {
    let fx = setup_with_jsonl(&[]);
    let big = vec![b'x'; 3 * 1024 * 1024];
    let (status, body) = post_bytes(&fx.state, "/api/import.db", big.clone(), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(String::from_utf8_lossy(&body).contains("not a SQLite database"));

    let mut blob = make_synthetic_db();
    blob.resize(3 * 1024 * 1024, 0);
    let (status, _) = post_bytes(
        &fx.state,
        "/api/sources/add",
        blob,
        &[("X-Source-Filename", "big.db")],
    )
    .await;
    assert_ne!(status, StatusCode::PAYLOAD_TOO_LARGE);

    let long = json!({ "plan": "x".repeat(3 * 1024 * 1024) });
    let (status, _) = post_json(&fx.state, "/api/plan", &long).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn remote_source_input_errors_are_client_errors() {
    let fx = setup_with_jsonl(&[]);
    let url = "/api/remote-sources";
    let ok = json!({ "label": "desk", "base_url": "http://127.0.0.1:9" });
    for bad in [
        json!({ "label": "  ", "base_url": "http://127.0.0.1:9" }),
        json!({ "label": "desk", "base_url": "/" }),
        json!({ "label": "desk", "base_url": "  " }),
        json!({ "label": "desk", "base_url": "not a url" }),
        json!({ "label": "desk", "base_url": "ftp://127.0.0.1" }),
        json!({ "label": "desk", "base_url": "http://" }),
    ] {
        let (status, body) = post_json(&fx.state, url, &bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].as_str().unwrap().contains("base_url"));
    }
    let (status, row) = post_json(&fx.state, url, &ok).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = post_json(&fx.state, url, &ok).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "same address twice");
    let spaced = json!({ "label": "desk", "base_url": " http://127.0.0.1:9/ " });
    let (status, _) = post_json(&fx.state, url, &spaced).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "same address, spaced");

    let (status, _) = post_json(&fx.state, &format!("{url}/999/sync"), &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let id = row["id"].as_i64().unwrap();
    post_json(
        &fx.state,
        &format!("{url}/{id}/toggle"),
        &json!({ "enabled": false }),
    )
    .await;
    let (status, _) = post_json(&fx.state, &format!("{url}/{id}/sync"), &json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "disabled source");
}

#[tokio::test]
async fn day_lists_equal_costs_in_one_order() {
    let mut records = Vec::new();
    for i in 0..12 {
        let mut r = assistant(
            &format!("a{i}"),
            "2026-04-10T05:00:00Z",
            "claude-opus-4-7",
            50,
        );
        r["sessionId"] = json!(format!("s{i:02}"));
        records.push(r);
    }
    let fx = setup_with_jsonl(&records);
    let conn = rusqlite::Connection::open(fx.state.db_path.as_ref()).unwrap();
    conn.execute(
        "UPDATE messages SET project_slug = 'p' || session_id, model = 'm' || session_id",
        [],
    )
    .unwrap();
    let (_, day) = get_json(&fx.state, "/api/day?date=2026-04-10").await;
    for (list, key) in [
        ("sessions", "id"),
        ("by_project", "key"),
        ("by_model", "key"),
    ] {
        let got: Vec<&str> = day[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r[key].as_str().unwrap())
            .collect();
        let mut want = got.clone();
        want.sort_unstable();
        assert_eq!(got.len(), 12, "{list}");
        assert_eq!(got, want, "{list}");
    }
}
