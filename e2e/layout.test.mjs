// node --test e2e/layout.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import * as L from "../src/layout.ts";

const area = { x: 0, y: 0, width: 1005, height: 600 };
const shape = (l) => (l.type === "pane" ? l.tabs.join("") : `(${shape(l.first)}${l.direction === "row" ? "|" : "/"}${shape(l.second)})`);
const start = () => L.newPane(["a", "b", "c"]);

test("splits, nests and collapses", () => {
  let l = start();
  l = L.splitPane(l, l.id, "right", "b");
  assert.equal(shape(l), "(ac|b)");
  l = L.splitPane(l, L.paneOf(l, "a").id, "top", "c");
  assert.equal(shape(l), "((c/a)|b)");
  l = L.removeTab(l, "a");
  assert.equal(shape(l), "(c|b)");
  l = L.placeTab(l, L.paneOf(l, "b").id, "c", 0);
  assert.equal(shape(l), "cb");
  assert.equal(l.active, "c");
});

test("a pane's only tab can't split from itself, and the last pane stays", () => {
  const l = L.newPane(["a"]);
  assert.equal(L.splitPane(l, l.id, "left", "a"), l);
  const empty = L.removeTab(l, "a");
  assert.deepEqual([empty.tabs, empty.active], [[], null]);
});

test("reorders within a pane", () => {
  const l = start();
  assert.equal(shape(L.placeTab(l, l.id, "a", 2)), "bac");
  assert.equal(shape(L.placeTab(l, l.id, "a", 3)), "bca");
  assert.equal(shape(L.placeTab(l, l.id, "c", 0)), "cab");
  assert.equal(shape(L.placeTab(l, l.id, "b", 1)), "abc");
  assert.equal(shape(L.placeTab(l, l.id, "b", 2)), "abc");
});

test("closing the active tab shows its neighbour", () => {
  const l = L.activate(start(), "b");
  assert.equal(L.removeTab(l, "b").active, "c");
  assert.equal(L.removeTab(L.activate(l, "c"), "c").active, "b");
});

test("measures whole pixels that fill the area", () => {
  let l = start();
  l = L.splitPane(l, l.id, "right", "b");
  l = L.setRatio(l, l.id, 0.333);
  const m = L.measure(l, area);
  assert.deepEqual(m.panes.map((p) => p.rect.x), [0, 338]);
  assert.equal(m.panes[1].rect.x + m.panes[1].rect.width, 1005);
  assert.equal(L.setRatio(l, l.id, 5).ratio, 0.9);
});

test("picks the nearest edge, or the middle", () => {
  assert.equal(L.dropSide(10, 300, area), "left");
  assert.equal(L.dropSide(500, 590, area), "bottom");
  assert.equal(L.dropSide(500, 300, area), null);
});
