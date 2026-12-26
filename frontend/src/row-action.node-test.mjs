import { test } from "node:test";
import assert from "node:assert/strict";
import { rowAction } from "./row-action.js";

const press = (props, key, over = {}) => {
  const row = {};
  const e = { key, target: row, currentTarget: row, prevented: false, preventDefault() { this.prevented = true; }, ...over };
  props.onKeyDown(e);
  return e;
};

test("rowAction runs on click, Enter and Space, and the row takes focus", () => {
  let runs = 0;
  const props = rowAction(() => { runs += 1; });
  assert.equal(props.tabIndex, 0);
  props.onClick();
  assert.equal(press(props, "Enter").prevented, true);
  assert.equal(press(props, " ").prevented, true, "Space must not scroll the page");
  assert.equal(press(props, "Enter", { repeat: true }).prevented, true);
  assert.equal(runs, 3, "a held key runs once");
});

test("rowAction leaves other keys and nested controls alone", () => {
  let runs = 0;
  const props = rowAction(() => { runs += 1; });
  assert.equal(press(props, "Tab").prevented, false);
  assert.equal(press(props, "Enter", { target: {} }).prevented, false);
  assert.equal(runs, 0);
});
