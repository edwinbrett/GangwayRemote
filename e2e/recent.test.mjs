// node --test e2e/recent.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { ago, parse, withOpened } from "../src/recent.ts";

test("the last one opened comes first, and only once", () => {
  const list = [{ id: "a", at: 1 }, { id: "b", at: 0 }];
  assert.deepEqual(withOpened(list, "b", 2), [{ id: "b", at: 2 }, { id: "a", at: 1 }]);
  let many = [];
  for (let i = 0; i < 80; i++) many = withOpened(many, `n${i}`, i);
  assert.equal(many.length, 50);
  assert.equal(many[0].id, "n79");
});

test("drops what it can't read", () => {
  assert.deepEqual(parse(null), []);
  for (const bad of ["", "{", "null", "5", '{"id":"a"}']) assert.deepEqual(parse(bad), []);
  assert.deepEqual(parse('[null, 3, {"id":"a"}, {"id":"b","at":4}]'), [{ id: "b", at: 4 }]);
});

test("says how long ago", () => {
  const now = Date.UTC(2026, 11, 29, 12);
  const minute = 60_000;
  assert.equal(ago(now - 20_000, now), "just now");
  assert.equal(ago(now + 5 * minute, now), "just now"); // The clock was set back.
  assert.equal(ago(now - minute, now), "1 minute ago");
  assert.equal(ago(now - 119 * minute, now), "1 hour ago");
  assert.equal(ago(now - 24 * 60 * minute, now), "yesterday");
  assert.equal(ago(now - 5 * 24 * 60 * minute, now), "5 days ago");
  assert.match(ago(now - 90 * 24 * 60 * minute, now), /2026/);
});
