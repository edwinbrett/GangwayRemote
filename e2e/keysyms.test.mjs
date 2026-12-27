// node --test e2e/keysyms.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { keyboard, keysym } from "../src/keysyms.ts";

const key = (key, code = "Key" + key.toUpperCase(), location = 0) => ({ key, code, location });

test("knows characters, named keys and both sides", () => {
  const all = [["a", 0x61], ["A", 0x41], ["é", 0xe9], ["€", 0x010020ac], ["😀", 0x0101f600], ["F1", 0xffbe], ["F12", 0xffc9], ["Delete", 0xffff], ["CapsLock", undefined], ["Dead", undefined], ["Process", undefined]];
  for (const [name, want] of all) assert.equal(keysym(key(name)), want, name);
  assert.equal(keysym(key("Shift", "ShiftLeft", 1)), 0xffe1);
  assert.equal(keysym(key("Control", "ControlRight", 2)), 0xffe4);
});

const typed = (...events) => {
  const out = [];
  const keys = keyboard((symbol, down) => out.push((down ? "+" : "-") + symbol.toString(16)));
  for (const [event, down] of events) keys.press(event, down);
  return out.join(" ");
};

test("lets go of what was pressed, not of what the key types by then", () => {
  const shift = key("Shift", "ShiftLeft", 1);
  assert.equal(typed([shift, true], [key("A"), true], [shift, false], [key("a"), false]), "+ffe1 +41 -ffe1 -41");
});

test("AltGr sends only the character", () => {
  const [control, altgr, at] = [key("Control", "ControlLeft", 1), key("AltGraph", "AltRight", 2), key("@", "KeyQ")];
  assert.equal(typed([control, true], [altgr, true], [at, true], [at, false], [control, false], [altgr, false]), "+ffe3 -ffe3 +40 -40");
});

test("Command lets go of the keys macOS says nothing about", () => {
  const meta = key("Meta", "MetaLeft", 1);
  assert.equal(typed([meta, true], [key("c"), true], [meta, false]), "+ffeb +63 -ffeb -63");
});
