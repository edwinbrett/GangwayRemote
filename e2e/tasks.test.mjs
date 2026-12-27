// node --test e2e/tasks.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { tasksFor } from "../src/tasks.ts";

const node = (id, parentId = null) => ({ id, parentId });
const nodes = [node("outer"), node("inner", "outer"), node("server", "inner"), node("other")];
const tasks = [null, "outer", "inner", "server", "other", "gone"].map((scope) => ({ name: String(scope), scope }));
const names = (at) => tasksFor(tasks, nodes, at).map((t) => t.name).join();

test("offers tasks for the connection, its folders and everything", () => {
  assert.equal(names(nodes[2]), "inner,null,outer,server");
  assert.equal(names(nodes[3]), "null,other");
});

test("a connection that isn't saved gets only the ones for everything", () => {
  assert.equal(names(node("quick", "outer")), "null");
});

test("folders in a loop don't hang it", () => {
  const loop = [node("a", "b"), node("b", "a")];
  assert.equal(tasksFor(tasks, loop, loop[0]).length, 1);
});
