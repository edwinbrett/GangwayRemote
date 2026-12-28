import assert from "node:assert/strict";
import test from "node:test";
import { fieldValue, homeOf, rebase } from "../src/shared.ts";

const node = (id, parentId, more = {}) => ({ id, parentId, name: id, host: id, port: null, credential: { mode: "inherit", username: "" }, ...more });

test("finds the shared folder that something is in", () => {
  const nodes = [node("team", null), node("web", "team"), node("a", "web"), node("own", null), node("x", "y"), node("y", "x")];
  const roots = new Set(["team"]);
  assert.equal(homeOf(nodes, roots, "a"), "team");
  assert.equal(homeOf(nodes, roots, "team"), "team");
  assert.equal(homeOf(nodes, roots, "own"), null);
  assert.equal(homeOf(nodes, roots, null), null);
  assert.equal(homeOf(nodes, roots, "x"), null);
});

test("puts an edit onto someone else's", () => {
  const before = node("a", "web");
  const now = { ...before, port: 22, notes: "theirs", added: 1 };
  // Fields in another order are still the same.
  const draft = { ...before, host: "mine", credential: { username: "", mode: "inherit" } };
  assert.deepEqual(rebase(before, draft, now), { node: { ...now, host: "mine" }, clashes: [] });
  assert.deepEqual(rebase(before, draft, { ...now, host: "theirs" }), { node: { ...now, host: "mine" }, clashes: ["host"] });
  // Both did the same.
  assert.deepEqual(rebase(before, draft, { ...now, host: "mine" }).clashes, []);
});

test("describes what clashed", () => {
  const nodes = [node("web", null, { name: "Web servers" })];
  assert.equal(fieldValue("parentId", "web", nodes), "Web servers");
  assert.equal(fieldValue("jump", "gone", nodes), "one that is gone");
  assert.equal(fieldValue("port", null, nodes), "Standard");
  assert.equal(fieldValue("credential", { mode: "prompt", username: "ana", domain: "CORP" }, nodes), "Ask when connecting, CORP\\ana");
  assert.equal(fieldValue("credential", { mode: "onepassword", username: "op://a/b/c", domain: "" }, nodes), "1Password");
  assert.equal(fieldValue("tunnels", [{ localPort: 1, host: "db", port: 2 }], nodes), "1 to db:2");
  assert.equal(fieldValue("viewOnly", false, nodes), "No");
});
