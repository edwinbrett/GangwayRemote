// node --test e2e/look.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { contrast, isColor, standOut, textOn } from "../src/colors.ts";
import { describe, summarize } from "../src/sessions.ts";

const of = (...states) => summarize(states.map((state) => ({ node: "a", state })));

test("sums up the sessions of a connection", () => {
  assert.equal(of(), null);
  assert.deepEqual(of("closed", "connected", "connecting"), { state: "connected", open: 2 });
  assert.deepEqual(of("waiting", "closed"), { state: "waiting", open: 1 });
  assert.equal(describe(of("connected")), "Connected");
  assert.equal(describe(of("waiting")), "Connecting");
  assert.equal(describe(of("closed")), "Disconnected");
  assert.equal(describe(of("connected", "connected"), true), "2 open sessions inside");
});

test("any highlight color stays readable", () => {
  assert.equal(Math.round(contrast("#000000", "#ffffff")), 21);
  for (const color of ["#000000", "#ffffff", "#ffff00", "#076ae1", "#808080", "#ff0000", "#00ff88", "#101040"]) {
    assert.ok(contrast(color, textOn(color)) >= 4.5, `text on ${color}`);
    for (const background of ["#dfe5ec", "#38423a"]) assert.ok(contrast(standOut(color, background, 3), background) >= 3, `${color} on ${background}`);
  }
  assert.equal(textOn("#076ae1"), "#ffffff");
  assert.equal(standOut("#076ae1", "#ffffff", 3), "#076ae1");
});

test("takes only whole colors", () => {
  assert.ok(isColor("#12abEF"));
  for (const bad of ["#123", "red", "#12345g", "#1234567", null, 5]) assert.ok(!isColor(bad));
});
