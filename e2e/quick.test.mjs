// node --test e2e/quick.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseAddress, shortAddress, webAddress } from "../src/quick.ts";

const short = (text, preferred) => {
  const a = parseAddress(text, preferred);
  return a && [a.kinds[0], a.username, a.host, a.port];
};

test("reads addresses", () => {
  assert.deepEqual(short("srv01"), ["rdp", "", "srv01", null]);
  assert.deepEqual(short(" 10.0.0.5:22 "), ["ssh", "", "10.0.0.5", 22]);
  assert.deepEqual(short("root@web.example.test:2222", "ssh"), ["ssh", "root", "web.example.test", 2222]);
  assert.deepEqual(short("CORP\\ana@srv"), ["rdp", "CORP\\ana", "srv", null]);
  assert.deepEqual(short("ana@corp.test@srv"), ["rdp", "ana@corp.test", "srv", null]);
  assert.deepEqual(short("SSH://box/"), ["ssh", "", "box", null]);
  assert.deepEqual(short("mac:5900"), ["vnc", "", "mac", 5900]);
  assert.deepEqual(short("vnc://mac"), ["vnc", "", "mac", null]);
  assert.deepEqual(short("fe80::1"), ["rdp", "", "fe80::1", null]);
  assert.deepEqual(short("[2001:db8::1]:23"), ["telnet", "", "2001:db8::1", 23]);
});

test("offers every protocol unless one is named", () => {
  assert.deepEqual(parseAddress("srv", "telnet").kinds, ["telnet", "rdp", "ssh", "vnc"]);
  assert.deepEqual(parseAddress("telnet://srv").kinds, ["telnet"]);
});

test("knows a serial port by its name", () => {
  for (const [text, host] of [["com3", "com3"], ["serial://COM12", "COM12"], ["/dev/ttyUSB0", "/dev/ttyUSB0"], ["\\\\.\\pipe\\my vm", "\\\\.\\pipe\\my vm"]]) assert.deepEqual(parseAddress(text), { kinds: ["serial"], host, port: null, username: "" });
  assert.equal(parseAddress("com3.example.test").kinds[0], "rdp");
});

test("knows a web page by its scheme", () => {
  assert.deepEqual(parseAddress(" HTTPS://nas.test:5001/ui?a=1 "), { kinds: ["web"], host: "HTTPS://nas.test:5001/ui?a=1", port: null, username: "" });
  assert.equal(webAddress("nas:5001"), "https://nas:5001");
  assert.equal(webAddress(" http://nas "), "http://nas");
  assert.equal(webAddress(" "), "");
  assert.equal(shortAddress("https://nas:5001/"), "nas:5001");
});

test("refuses what can't be an address", () => {
  for (const text of ["", "two words", "@srv", "srv:", "srv:0", "srv:70000", "srv:abc", "-srv", "a b@srv", "http://", "https://a b", "ftp://srv"]) assert.equal(parseAddress(text), null, text);
});
