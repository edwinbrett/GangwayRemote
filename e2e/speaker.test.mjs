import assert from "node:assert/strict";
import { test } from "node:test";
import { slot } from "../src/speaker.ts";

test("pieces of sound follow each other without gaps", () => {
  assert.equal(slot(5, 0), 5.1);
  // The clock starts at zero.
  assert.equal(slot(0, 0), 0.1);
  assert.equal(slot(5.05, 5.15), 5.15);
});
test("sound that falls behind is dropped", () => {
  assert.equal(slot(5, 5.6), null);
  assert.equal(slot(5, 5.4), 5.4);
});
