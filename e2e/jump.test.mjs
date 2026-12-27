import assert from "node:assert/strict";
import { test } from "node:test";
import { folderJump, jumpOf } from "../src/jump.ts";

const node = (id, parentId = null, jump = null) => ({ id, parentId, jump });

test("takes the jump host of the nearest folder that sets one", () => {
  const nodes = [node("outer", null, "a"), node("inner", "outer"), node("off", "outer", ""), node("a"), node("b"), node("web", "inner")];
  assert.equal(jumpOf(nodes, nodes[5]).id, "a");
  assert.equal(jumpOf(nodes, node("x", "off")), null);
  assert.equal(jumpOf(nodes, node("x", "inner", "b")).id, "b");
  assert.equal(jumpOf(nodes, node("x", "inner", "")), null);
  assert.equal(folderJump(nodes, node("x", "inner", "b")).id, "a");
});

test("a jump host inside its own folder is reached directly", () => {
  const nodes = [node("site", null, "bastion"), node("bastion", "site"), node("web", "site")];
  assert.equal(jumpOf(nodes, nodes[1]), null);
  assert.equal(jumpOf(nodes, nodes[2]).id, "bastion");
});
