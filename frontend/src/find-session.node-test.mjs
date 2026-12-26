import { test } from "node:test";
import assert from "node:assert/strict";
import { findSession } from "./find-session.js";

const sessions = [
  { id: "aaaaaaaa", fullId: "aaaaaaaa-1" },
  { id: "bbbbbbbb", fullId: "bbbbbbbb-1" },
  { id: "bbbbbbbb", fullId: "bbbbbbbb-2" },
];

test("a link with the full id finds its session, also when two share 8 characters", () => {
  assert.equal(findSession(sessions, "bbbbbbbb-2"), sessions[2]);
});

test("a short id finds the first match", () => {
  assert.equal(findSession(sessions, "aaaaaaaa"), sessions[0]);
});

test("a session that is not in the list is not replaced by another one", () => {
  assert.equal(findSession(sessions, "cccccccc-1"), null);
  assert.equal(findSession(sessions, null), null);
});
