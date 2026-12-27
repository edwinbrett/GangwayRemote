// Drives the real Session Manager window over the WebView2 debug port.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawn } from "node:child_process";
import net from "node:net";
import path from "node:path";

// Add "bench" as a last argument to only time RDP.
const [app, servers, fakeOpDir, out, mode] = process.argv.slice(2);
const dataDir = path.join(out, "data");
rmSync(out, { recursive: true, force: true });
mkdirSync(dataDir, { recursive: true });
const cred = (mode, username = "") => ({ mode, username, domain: "", passwordRef: "", privateKey: "" });
const node = (id, name, kind, port, credential, parentId = null) => ({ id, parentId, name, kind, host: "127.0.0.1", port, credential, notes: "" });
writeFileSync(path.join(dataDir, "connections.json"), JSON.stringify({ version: 1, nodes: [
  { id: "lab", parentId: null, name: "Lab", kind: "folder", credential: cred("prompt", "user") },
  node("ssh", "Test SSH", "ssh", 2222, cred("inherit"), "lab"),
  node("tel", "Test Telnet", "telnet", 2323, cred("inherit"), "lab"),
  node("rdp", "Test RDP", "rdp", 3390, cred("inherit"), "lab"),
  { ...node("private", "RDP without clipboard", "rdp", 3390, cred("inherit"), "lab"), shareClipboard: false },
  node("slow", "RDP over a slower network", "rdp", 3490, cred("inherit"), "lab"),
  node("old", "Older RDP", "rdp", 3391, cred("inherit"), "lab"),
] }));

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let log = "";
const server = spawn(servers, { stdio: ["ignore", "pipe", "pipe"] });
server.stdout.on("data", (d) => (log += d));
server.stderr.on("data", (d) => (log += d));
const results = [];
const check = (name, ok, detail = "") => {
  results.push(!!ok);
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail !== "" ? "  [" + detail + "]" : ""}`);
};
const until = async (what, fn, ms = 10000) => {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) throw new Error("timed out: " + what);
    await sleep(50);
  }
};

const child = spawn(app, { env: { ...process.env, PATH: fakeOpDir + ";" + process.env.PATH, SESSION_MANAGER_DATA_DIR: dataDir, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=9333", WEBVIEW2_USER_DATA_FOLDER: path.join(out, "wv") }, stdio: "ignore" });
let ws, next = 0;
const waiting = new Map();
const errors = [];
const cdp = (method, params = {}) => new Promise((res, rej) => {
  const id = ++next;
  waiting.set(id, { res, rej });
  ws.send(JSON.stringify({ id, method, params }));
});
const js = async (expression) => {
  const r = await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
};
const shot = async (name) => writeFileSync(path.join(out, name + ".png"), Buffer.from((await cdp("Page.captureScreenshot")).data, "base64"));
const text = (t) => cdp("Input.insertText", { text: t });
const press = async (key, code, vk) => {
  await cdp("Input.dispatchKeyEvent", { type: key === "Enter" ? "keyDown" : "rawKeyDown", key, code, windowsVirtualKeyCode: vk, ...(key === "Enter" && { text: "\r" }) });
  await cdp("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: vk });
};
const click = async (x, y) => {
  await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
};
const button = (label) => js(`(() => { const b = [...document.querySelectorAll("dialog button, .picker button")].find((b) => b.textContent.trim() === ${JSON.stringify(label)}); b?.click(); return !!b; })()`);
const openNode = (id) => js(`document.getElementById("node-${id}").dispatchEvent(new MouseEvent("dblclick", { bubbles: true }))`);
const dialog = () => js(`document.querySelector("dialog")?.innerText ?? ""`);
const screen = () => js(`[...document.querySelectorAll(".session:not([hidden]) .xterm-rows > div")].map((d) => d.textContent).join("\\n")`);
const notice = () => js(`document.querySelector(".session:not([hidden]) .notice")?.innerText ?? ""`);
const pixel = (fx, fy) => js(`(() => { const c = document.querySelector(".session:not([hidden]) canvas"); return [...c.getContext("2d").getImageData(Math.floor(c.width * ${fx}), Math.floor(c.height * ${fy}), 1, 1).data].slice(0, 3).join(); })()`);
const trustThenPassword = async (password) => {
  await until("trust prompt", async () => (await dialog()).includes("Trust this server?"));
  await button("Trust and connect");
  await until("password prompt", async () => (await dialog()).includes("Password for user"));
  await text(password);
  await press("Enter", "Enter", 13);
};

// Codecs may be a few levels off.
const near = (pixel, want) => pixel.split(",").every((v, i) => Math.abs(v - want.split(",")[i]) <= 12);
const COLOURS = ["255,0,0", "0,255,0", "0,0,255", "255,255,255"];
const quadrants = async () => [await pixel(0.25, 0.25), await pixel(0.75, 0.25), await pixel(0.25, 0.75), await pixel(0.75, 0.75)];
const goodPicture = async () => (await quadrants()).every((p, i) => near(p, COLOURS[i]));
const desktopBox = () => js(`(() => { const c = document.querySelector(".session:not([hidden]) canvas"), r = c.getBoundingClientRect(); const s = c.parentElement; return { x: r.x, y: r.y, w: r.width, h: r.height, cw: c.width, ch: c.height, pw: s.clientWidth, ph: s.clientHeight, cursor: c.style.cursor }; })()`);
const openDesktop = async (id, trusted = false) => {
  await openNode(id);
  await until("password prompt", async () => (await dialog()).includes("Password for user"));
  await text("pass");
  await press("Enter", "Enter", 13);
  if (!trusted) {
    await until("trust prompt", async () => (await dialog()).includes("Trust this server?"));
    await button("Trust and connect");
  }
  await until("picture", goodPicture);
};
/** Milliseconds from a click to its mark being drawn, and to draw 60 changing full desktops. */
const timeDesktop = async () => {
  const box = await desktopBox();
  const times = [];
  for (let i = 0; i < 12; i++) {
    const [fx, fy] = [0.6 + (i % 4) * 0.1, 0.6 + Math.floor(i / 4) * 0.12];
    const drawn = js(`new Promise((done) => { const c = document.querySelector(".session:not([hidden]) canvas"), g = c.getContext("2d"); let start; const limit = performance.now() + 3000; c.addEventListener("pointerdown", () => { start = performance.now(); }, { once: true, capture: true }); const look = () => { const p = g.getImageData(c.width * ${fx} - 12, c.height * ${fy} - 12, 1, 1).data; (start && p[0] < 90) || performance.now() > limit ? done(performance.now() - start) : setTimeout(look, 1); }; look(); })`);
    await sleep(40);
    await click(box.x + box.w * fx, box.y + box.h * fy);
    times.push(await drawn);
  }
  times.sort((a, b) => a - b);
  await js(`(() => { const p = CanvasRenderingContext2D.prototype; window.painted = 0; p.realPut ??= p.putImageData; p.putImageData = function (...a) { window.painted += (a[0].width * a[0].height) / (this.canvas.width * this.canvas.height); return this.realPut(...a); }; })()`);
  const start = Date.now();
  await press("b", "KeyB", 66);
  await until("burst", async () => (await js("window.painted")) > 0.5 && near(await pixel(0.75, 0.75), COLOURS[3]) && (await goodPicture()), 40000);
  const burst = Date.now() - start;
  return { click: Math.round(times[6]), worst: Math.round(times[11]), burst, frames: Math.round(await js("window.painted")) };
};

/** Port 3490 is the RDP server behind a 50 Mbit/s link with 10 ms of delay. */
let carried = 0;
const slowLink = () => net.createServer((client) => {
  const upstream = net.connect(3390, "127.0.0.1");
  client.setNoDelay(true), upstream.setNoDelay(true);
  let free = 0;
  upstream.on("data", (d) => {
    carried += d.length;
    const now = performance.now();
    free = Math.max(free, now) + d.length / 6250;
    setTimeout(() => client.write(d), free + 10 - now);
    // Hold the server back like a real link does.
    if (free - now > 40) upstream.pause(), setTimeout(() => upstream.resume(), free - now - 20);
  });
  client.on("data", (d) => upstream.write(d));
  for (const [a, b] of [[client, upstream], [upstream, client]]) a.on("error", () => {}), a.on("close", () => b.destroy());
}).listen(3490, "127.0.0.1");

const step = async (name, fn) => {
  try {
    await fn();
  } catch (e) {
    check(name, false, e.message);
    if (ws) await shot("fail-" + name.replace(/\W+/g, "-")).catch(() => {});
  }
};

try {
  await until("servers", () => log.includes("servers ready"));
  const page = await until("webview", async () => {
    try {
      return (await (await fetch("http://127.0.0.1:9333/json")).json()).find((t) => t.type === "page");
    } catch {}
  }, 15000);
  ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.method === "Runtime.exceptionThrown") errors.push(d.params.exceptionDetails.exception?.description ?? "exception");
    if (d.method === "Log.entryAdded" && d.params.entry.level === "error") errors.push(d.params.entry.text);
    const w = waiting.get(d.id);
    if (w) waiting.delete(d.id), d.error ? w.rej(new Error(d.error.message)) : w.res(d.result);
  };
  await cdp("Runtime.enable");
  await cdp("Log.enable");
  await until("tree", () => js(`!!document.getElementById("node-ssh")`));
  await shot("1-start");

  if (mode === "bench") {
    slowLink();
    const start = Date.now();
    await openDesktop("slow");
    console.log(`first picture ${Date.now() - start} ms, ${(carried / 1e6).toFixed(2)} MB`);
    carried = 0;
    console.log(JSON.stringify(await timeDesktop()), `${(carried / 1e6).toFixed(2)} MB`);
    throw new Error("bench finished");
  }

  await step("ssh", async () => {
    await openNode("ssh");
    await trustThenPassword("wrong");
    await until("second password prompt", async () => (await dialog()).includes("Password for user") && /ok=false/.test(log));
    check("SSH: wrong password is rejected and asked again", true);
    await text("pass");
    await press("Enter", "Enter", 13);
    await until("shell", async () => (await screen()).includes("SSH-READY"));
    check("SSH: trusts host, signs in, opens shell", true, log.match(/ssh pty .*/)?.[0]);
    await text("hello");
    await until("echo", async () => (await screen()).includes("$ hello"));
    check("SSH: typing round-trips", true);
    await shot("2-ssh");
    const start = Date.now();
    await text("F");
    await until("flood", async () => (await screen()).includes("FLOOD-DONE"), 30000);
    check("SSH: 60,000-line burst arrives complete", true, `${Date.now() - start} ms`);
    await text("\u0004");
    await until("ended", async () => (await notice()).includes("Session ended"));
    check("SSH: logging out ends the tab cleanly", true);
  });

  await step("ssh-1password", async () => {
    await js(`[...document.querySelectorAll(".toolbar button")].find((b) => b.textContent === "New connection").click()`);
    await until("editor", async () => (await dialog()).includes("New connection"));
    const fill = (label, value) => js(`(() => { const l = [...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === ${JSON.stringify(label)}); const i = l.querySelector("input,select"); const p = i.tagName === "SELECT" ? HTMLSelectElement : HTMLInputElement; Object.getOwnPropertyDescriptor(p.prototype, "value").set.call(i, ${JSON.stringify(value)}); i.dispatchEvent(new Event(i.tagName === "SELECT" ? "change" : "input", { bubbles: true })); })()`);
    await fill("Host name or IP address", "127.0.0.1");
    await fill("Port", "2222");
    await fill("Name", "Via 1Password");
    await fill("Credentials", "onepassword");
    await until("picker button", () => button("Choose from 1Password…"));
    await until("unlock button", () => button("Unlock and list vaults"));
    await until("vaults", () => js(`!!document.querySelector('select[aria-label="Vault"] option[value="v1"]')`));
    await js(`(() => { const s = document.querySelector('select[aria-label="Vault"]'); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, "v1"); s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
    await until("item", () => button("Test box"));
    await until("reference filled", () => js(`[...document.querySelectorAll("dialog input")].some((i) => i.value === "op://Servers/Test box/password")`));
    await shot("3-1password");
    await button("Save");
    await until("saved", async () => (await dialog()) === "");
    const saved = readFileSync(path.join(dataDir, "connections.json"), "utf8");
    check("1Password: picker saves references only", saved.includes("op://Servers/Test box/password") && !/"pass"/.test(saved));
    const before = (log.match(/ok=true/g) ?? []).length;
    await openNode(JSON.parse(saved).nodes.find((n) => n.name === "Via 1Password").id);
    await until("shell", async () => (await screen()).includes("SSH-READY"));
    check("1Password: connects with no prompts, host already trusted", (log.match(/ok=true/g) ?? []).length === before + 1);
  });

  await step("telnet", async () => {
    await openNode("tel");
    await until("banner", async () => (await screen()).includes("TELNET-READY"));
    await text("admin");
    await until("echo", async () => (await screen()).includes("login: admin"));
    check("Telnet: negotiates, shows banner, no double echo", !(await screen()).includes("aaddmmiinn"));
  });

  for (const [id, kind] of [["old", "RDP (older server)"], ["rdp", "RDP"]]) {
    await step(id, async () => {
      const from = log.length;
      await openDesktop(id);
      check(`${kind}: NLA sign-in and correct picture`, true, (await quadrants()).join(" "));
      if (id === "rdp") check("RDP: uses the graphics pipeline with H.264", /H\.264 true/.test(log.slice(from)), log.slice(from).match(/rdp graphics ready (\w+)/)?.[1]);
      const box = await desktopBox();
      const ratio = await js("devicePixelRatio");
      check(`${kind}: desktop matches the window`, Math.abs(box.pw * ratio - box.cw) < 2 && Math.abs(box.ph * ratio - box.ch) < 2, `desktop ${box.cw}x${box.ch}, pane ${box.pw}x${box.ph}`);
      await until("cursor", async () => (await desktopBox()).cursor.includes("url("));
      check(`${kind}: pointer is drawn locally`, / 5 6, default$/.test((await desktopBox()).cursor));
      await click(box.x + box.w * 0.75, box.y + box.h * 0.75);
      await until("click marker", async () => near(await pixel(0.74, 0.75), "0,0,0"));
      check(`${kind}: click lands where expected`, true);
      await press("a", "KeyA", 65);
      await press("ArrowLeft", "ArrowLeft", 37);
      await until("keys", () => /Pressed \{ code: 30, extended: false/.test(log.slice(from)) && /Pressed \{ code: 75, extended: true/.test(log.slice(from)));
      check(`${kind}: normal and extended keys arrive`, true);
      const time = await timeDesktop();
      check(`${kind}: keeps up`, time.click < 100 && time.burst < 10000, `click to picture ${time.click} ms, 60 full desktops ${time.burst} ms`);
      await shot("4-" + id);
      await cdp("Emulation.setDeviceMetricsOverride", { width: 1000, height: 640, deviceScaleFactor: 1, mobile: false });
      await until("resize", async () => (await desktopBox()).cw < box.cw - 50 && (await goodPicture()));
      check(`${kind}: desktop resizes live with the window`, true, log.slice(from).match(/rdp resize to .*/)?.[0]);
      if (id === "rdp") {
        await shot("5-rdp-resized");
        await cdp("Emulation.setDeviceMetricsOverride", { width: 1000, height: 640, deviceScaleFactor: 1.5, mobile: false });
        // The page only hears about the simulated scaling when it next paints.
        await shot("5-rdp-scaled");
        await until("sharp", async () => { const b = await desktopBox(); return Math.abs(b.cw - b.pw * 1.5) < 2 && Math.abs(b.w - b.pw) < 2 && (await goodPicture()); });
        check("RDP: uses every pixel of a display scaled to 150%", true, await desktopBox().then((b) => `${b.cw}x${b.ch} shown at ${Math.round(b.w)}x${Math.round(b.h)}`));
      }
      await cdp("Emulation.clearDeviceMetricsOverride");
    });
  }

  await step("clipboard", async () => {
    const helper = spawn("powershell", ["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", path.join(import.meta.dirname, "clipboard.ps1")], { stdio: ["pipe", "pipe", "inherit"] });
    let buffer = "";
    helper.stdout.on("data", (d) => (buffer += d));
    const reply = async () => {
      await until("clipboard helper", () => buffer.includes("\n"), 15000);
      const line = buffer.slice(0, buffer.indexOf("\n")).trim();
      buffer = buffer.slice(buffer.indexOf("\n") + 1);
      return line;
    };
    const ask = (line) => (helper.stdin.write(line + "\n"), reply());
    const getText = async () => Buffer.from(await ask("get"), "base64").toString();
    const refocus = () => js(`(() => { const c = document.querySelector(".session:not([hidden]) canvas"); c.blur(); c.focus(); })()`);
    try {
      await reply();
      let from = log.length;
      await ask("set " + Buffer.from("from this PC \u00e9\u2713").toString("base64"));
      await refocus();
      await until("text to arrive", () => log.slice(from).includes('rdp clip text Ok("from this PC \u00e9\u2713")'));
      check("Clipboard: text copied here pastes there", true);

      from = log.length;
      await press("c", "KeyC", 67);
      await until("text to come back", async () => (await getText()) === "from the server \u2713\r\nline two");
      await refocus();
      await sleep(300);
      check("Clipboard: text copied there pastes here", true);
      check("Clipboard: received text isn't offered back", !log.slice(from).includes("rdp clip offered"));

      await ask("setimage");
      await refocus();
      await until("image to arrive", () => /rdp clip image 4x3 first \[200, 20, 10/.test(log.slice(from)));
      check("Clipboard: image copied here pastes there", true);
      await press("i", "KeyI", 73);
      await until("image to come back", async () => (await ask("getimage")) === "3x2 FFFF8000");
      check("Clipboard: image copied there pastes here", true);

      from = log.length;
      await openDesktop("private", true);
      await ask("set " + Buffer.from("not for the server").toString("base64"));
      await refocus();
      await press("c", "KeyC", 67);
      await sleep(500);
      check("Clipboard: nothing crosses when sharing is off", !log.slice(from).includes("rdp clip") && (await getText()) === "not for the server");
      await js(`document.getElementById("node-private").click()`);
      await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
      await until("editor", async () => (await dialog()).includes("Share the clipboard"));
      check("Clipboard: the setting shows in the editor", await js(`document.querySelector('dialog input[type="checkbox"]').checked === false`));
      await cdp("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] });
      await shot("7-editor-light");
      await cdp("Emulation.setEmulatedMedia", { features: [] });
      await button("Cancel");
    } finally {
      const ended = new Promise((r) => helper.on("exit", r));
      helper.stdin.end();
      await ended;
    }
  });

  await step("close", async () => {
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
    await openNode("rdp");
    await until("password prompt", async () => (await dialog()).includes("Password for user"));
    await button("Cancel");
    await until("cancelled", async () => (await notice()).includes("Cancelled"));
    check("Cancelling a prompt ends the session with a way to reconnect", (await notice()).includes("Reconnect"));
    await shot("6-cancelled");
  });
  check("No errors in the UI console", errors.length === 0, errors.slice(0, 3).join(" | "));
} catch (e) {
  check("run", false, e.message);
} finally {
  child.kill();
  server.kill();
  writeFileSync(path.join(out, "servers.log"), log);
  console.log(`${results.filter(Boolean).length}/${results.length} passed`);
  process.exit(results.every(Boolean) ? 0 : 1);
}
