// node --test e2e/broadcast.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { inputFor, isTyped } from "../src/broadcast.ts";

test("passes on keys and pastes", () => {
  for (const typed of ["a", "ls -l", "\r", "\x03", "\x1b", "\x1b[A", "\x1bOA", "\x1b[1;5C", "\x1b[3~", "\x1b[Z", "\x1bP", "\x1b]", "\x1bb", "\x1b[200~two\rlines\x1b[201~", "\u00e9"])
    assert.ok(isTyped(typed), JSON.stringify(typed));
});

test("keeps a terminal's own answers and the mouse to itself", () => {
  for (const report of ["\x1b[?1;2c", "\x1b[>0;276;0c", "\x1b[0n", "\x1b[12;40R", "\x1b[?12;40R", "\x1b[?2004;1$y", "\x1b[8;24;80t", "\x1b[I", "\x1b[O", "\x1bP1$r0m\x1b\\", "\x1b]11;rgb:1111/1616/1d1d\x1b\\", "\x1b[<0;10;5M", "\x1b[M !!"])
    assert.ok(!isTyped(report), JSON.stringify(report));
});

test("fits arrow keys and pastes to what the other terminal expects", () => {
  const shell = { applicationCursorKeysMode: false, bracketedPasteMode: true };
  const editor = { applicationCursorKeysMode: true, bracketedPasteMode: false };
  assert.equal(inputFor("\x1b[A", editor), "\x1bOA");
  assert.equal(inputFor("\x1bOH", shell), "\x1b[H");
  assert.equal(inputFor("\x1b[1;5A", editor), "\x1b[1;5A");
  assert.equal(inputFor("\x1b[200~a\rb\x1b[201~", editor), "a\rb");
  assert.equal(inputFor("\x1b[200~a\rb\x1b[201~", shell), "\x1b[200~a\rb\x1b[201~");
  assert.equal(inputFor("x", editor), "x");
});
