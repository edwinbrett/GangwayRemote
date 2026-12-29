// Drives the real Gangway Remote window over the WebView2 debug port.
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { spawn } from "node:child_process";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { prepare, testFiles } from "./files.mjs";
import { BITWARDEN_NODES, testBitwarden } from "./bitwarden.mjs";
import { testBroadcast } from "./broadcast.mjs";
import { JUMP_NODES, testJump } from "./jump.mjs";
import { TASKS, testTasks } from "./tasks.mjs";
import { testTunnels, TUNNEL_NODES } from "./tunnels.mjs";
import { SERIAL_NODES, testSerial } from "./serial.mjs";
import { testVnc, VNC_NODES } from "./vnc.mjs";
import { testWeb, WEB_NODES } from "./web.mjs";
import { MANAGE_NODES, testManage } from "./manage.mjs";
import { testShared } from "./shared.mjs";
import { testLook } from "./look.mjs";

// Add "bench" as a last argument to only time RDP, or the start of a step's name to only run that.
const [app, servers, fakeOpDir, out, mode] = process.argv.slice(2);
const dataDir = path.join(out, "data");
rmSync(out, { recursive: true, force: true });
mkdirSync(dataDir, { recursive: true });
const fakeBw = path.join(out, "bw");
mkdirSync(fakeBw);
writeFileSync(path.join(fakeBw, "log"), "");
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
  node("dropssh", "Unsteady SSH", "ssh", 2322, cred("inherit"), "lab"),
  { ...node("gwrdp", "Behind a gateway", "rdp", 3390, cred("prompt", "user")), host: "inside.test", gateway: { host: "127.0.0.1:4443", credential: cred("prompt", "gwuser") } },
  { ...node("gwsame", "Same sign-in at the gateway", "rdp", 3391, cred("prompt", "user")), host: "inside.test", gateway: { host: "127.0.0.1:4443", credential: cred("inherit") } },
  { ...node("gwdenied", "Not allowed", "rdp", 3390, cred("prompt", "user")), host: "denied.test", gateway: { host: "127.0.0.1:4443", credential: cred("inherit") } },
  node("droprdp", "Unsteady RDP", "rdp", 3392, cred("inherit"), "lab"),
  { ...node("everywhere", "On all displays", "rdp", 3393, cred("inherit"), "lab"), allDisplays: true },
  { id: "keys", parentId: null, name: "Keys", kind: "folder", credential: { ...cred("prompt", "agent"), sshAgent: true } },
  node("anykey", "Any key", "ssh", 2222, cred("inherit"), "keys"),
  node("rsakey", "RSA key", "ssh", 2222, { ...cred("prompt", "rsa"), sshAgent: true }),
  node("declined", "Declined key", "ssh", 2222, { ...cred("prompt", "declined"), sshAgent: true }),
  node("seventh", "Seventh key", "ssh", 2222, { ...cred("prompt", "last"), sshAgent: true }),
  node("gone", "Missing key", "ssh", 2222, { ...cred("prompt", "agent"), sshAgent: true, agentKey: "SHA256:gone", agentKeyName: "Lost key" }),
  node("droptask", "Unsteady with a task", "ssh", 2422, cred("inherit"), "keys"),
  node("dropcast", "Unsteady in a broadcast", "ssh", 2522, cred("inherit"), "keys"),
  ...JUMP_NODES,
  ...TUNNEL_NODES,
  ...VNC_NODES,
  ...SERIAL_NODES,
  ...BITWARDEN_NODES,
  ...WEB_NODES,
  ...MANAGE_NODES,
], tasks: TASKS }));

const places = prepare(out);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let log = "";
const server = spawn(servers, { env: { ...process.env, SFTP_ROOT: places.root, FAKE_BW: fakeBw }, stdio: ["ignore", "pipe", "pipe"] });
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

// The browser slows down windows that happen to be covered, which would make timing depend on what else is on screen.
const start = (dataDir, more = {}) => spawn(app, { env: { ...process.env, USERNAME: "anna", USER: "anna", PATH: fakeOpDir + ";" + process.env.PATH, GANGWAY_DATA_DIR: dataDir, FAKE_BW: fakeBw, ...(mode !== "real-displays" && { GANGWAY_DISPLAYS: "200,100,1000,700,100;1200,150,800,600,150" }), GANGWAY_DOWNLOADS: places.downloads, GANGWAY_POWERSHELL_SETUP: path.join(import.meta.dirname, "manage.ps1"), GANGWAY_POWERSHELL_LOG: path.join(out, "manage.log"), GANGWAY_SSH_AGENT: "\\\\.\\pipe\\gangway-test-agent", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=0 --disable-features=CalculateNativeWinOcclusion", ...more }, stdio: "ignore" });
const child = start(dataDir);
let ws, next = 0;
const waiting = new Map();
const errors = [];
const cdp = (method, params = {}) => new Promise((res, rej) => {
  const id = ++next;
  waiting.set(id, { res, rej });
  ws.send(JSON.stringify({ id, method, params }));
});
/** Pages of the app's own windows ("ui"), or web pages in its tabs ("web"). Each is a browser that writes down its port. */
const targets = async (profile = "ui", data = dataDir) => {
  const [port] = readFileSync(path.join(data, profile, "EBWebView", "DevToolsActivePort"), "utf8").split("\n");
  return (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter((t) => t.type === "page");
};
// Each window is a page with its own debugger. `ws` is the one being driven.
const known = new Set();
const newWindow = async (data = dataDir) => {
  let page;
  try {
    page = (await targets("ui", data)).find((t) => !known.has(t.id));
  } catch {}
  if (!page) return;
  known.add(page.id);
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => ((socket.onopen = r), (socket.onerror = j)));
  socket.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.method === "Runtime.exceptionThrown") errors.push(d.params.exceptionDetails.exception?.description ?? "exception");
    if (d.method === "Log.entryAdded" && d.params.entry.level === "error") errors.push(d.params.entry.text);
    const w = waiting.get(d.id);
    if (w) waiting.delete(d.id), d.error ? w.rej(new Error(d.error.message)) : w.res(d.result);
  };
  ws = socket;
  await cdp("Runtime.enable");
  await cdp("Log.enable");
  return socket;
};
/** Clicks the X of the test app's window with this title, never another copy's. */
const closeWindow = (title) => new Promise((done) => spawn("powershell", ["-NoProfile", "-Command", `Add-Type 'using System; using System.Runtime.InteropServices; public class W { [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr p, IntPtr after, string c, string t); [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid); [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l); }'; $h = [IntPtr]::Zero; $found = 'none'; while (($h = [W]::FindWindowEx([IntPtr]::Zero, $h, [NullString]::Value, '${title}')) -ne [IntPtr]::Zero) { $owner = 0; [void][W]::GetWindowThreadProcessId($h, [ref]$owner); if ($owner -eq ${child.pid}) { $found = [W]::PostMessage($h, 16, 0, 0); break } }; $found`]).stdout.on("data", (d) => done(String(d).trim())));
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

/** Accepts a server if this step is the first to meet it. */
const trustIfAsked = async () => {
  if ((await dialog()).includes("Trust this server?")) await button("Trust and connect");
};
/** A link to one of the servers that can be cut and restored. */
const unsteadyLink = async (port, target) => {
  const sockets = new Set();
  const link = net.createServer((client) => {
    const upstream = net.connect(target, "127.0.0.1");
    for (const [a, b] of [[client, upstream], [upstream, client]]) {
      sockets.add(a);
      a.pipe(b);
      a.on("error", () => {}).on("close", () => (sockets.delete(a), b.destroy()));
    }
  });
  const up = () => new Promise((done) => link.listen(port, "127.0.0.1", done));
  const down = () => new Promise((done) => {
    link.close(done);
    // A reset, as when a network or a machine goes away.
    for (const socket of sockets) socket.resetAndDestroy();
  });
  await up();
  return { up, down };
};

let mainWindow;
const others = [];
const step = async (name, fn) => {
  if (mode && !name.startsWith(mode)) return;
  if (mainWindow) ws = mainWindow;
  try {
    await fn();
  } catch (e) {
    check(name, false, e.message);
    if (ws) await shot("fail-" + name.replace(/\W+/g, "-")).catch(() => {});
  }
};

try {
  await until("servers", () => log.includes("servers ready"));
  mainWindow = await until("webview", () => newWindow(), 15000);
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
    await js(`document.querySelector('.toolbar button[aria-label="Add"]').click()`);
    await until("plus menu", () => js(`(() => { const b = [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "New connection"); b?.click(); return !!b; })()`));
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

  await step("bitwarden", () => {
    const from = log.length;
    return testBitwarden({
      check, until, js, text, press, button, dialog, screen, notice, shot, openNode,
      serverLog: () => log.slice(from),
      dir: fakeBw,
      documentFile: path.join(dataDir, "connections.json"),
    });
  });

  await step("agent", async () => {
    // Runs on its own too, before anything has trusted the server.
    const trustIfAsked = async () => (await dialog()).includes("Trust this server?") && (await button("Trust and connect"));
    const fails = async (id, message) => {
      await openNode(id);
      await until(message, async () => (await trustIfAsked(), (await notice()).includes(message)));
      return (await dialog()) === "";
    };
    const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
    let from = log.length;
    await openNode("anykey");
    await until("shell", async () => (await trustIfAsked(), (await screen()).includes("SSH-READY")));
    let since = log.slice(from);
    check("Agent: signs in with whichever key the server accepts, set on the folder", /signed Work laptop for agent ssh-ed25519 ok=true/.test(since) && (await dialog()) === "");
    check("Agent: only asks 1Password to sign with a key the server accepts", (since.match(/asked to sign/g) ?? []).length === 1 && since.includes("offered Old laptop"));
    await closeTab();

    from = log.length;
    await openNode("rsakey");
    await until("shell", async () => (await screen()).includes("SSH-READY"));
    check("Agent: RSA keys sign with SHA-2", /signed Build server for rsa rsa-sha2-512 ok=true/.test(log.slice(from)), log.slice(from).match(/ssh key signed .*/)?.[0]);
    await closeTab();

    check("Agent: declining in 1Password ends it, without asking for a password", await fails("declined", "1Password didn't approve"));
    await closeTab();
    check("Agent: a key that is gone is named", await fails("gone", `"Lost key" isn't in the 1Password SSH agent`));
    await closeTab();
    from = log.length;
    const stopped = await fails("seventh", "Choose this server's key");
    check("Agent: stops before a server would hang up, and says what to do", stopped && (log.slice(from).match(/key offered/g) ?? []).length === 5, (await notice()).split("\n")[0]);
    await closeTab();

    await js(`document.getElementById("node-seventh").click()`);
    await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
    const field = `[...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === "Key in 1Password")?.querySelector("select")`;
    await until("keys", () => js(`${field}?.options.length === 8`));
    await js(`(() => { const s = ${field}; Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, [...s.options].find((o) => o.text === "Spare 3").value); s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
    await shot("18-agent");
    await button("Save");
    await until("saved", async () => (await dialog()) === "");
    from = log.length;
    await openNode("seventh");
    await until("shell", async () => (await screen()).includes("SSH-READY"));
    since = log.slice(from);
    const saved = JSON.parse(readFileSync(path.join(dataDir, "connections.json"), "utf8")).nodes.find((n) => n.id === "seventh").credential;
    check("Agent: a key chosen in the editor is the only one offered", (since.match(/key offered/g) ?? []).length === 1 && since.includes("signed Spare 3") && saved.agentKeyName === "Spare 3" && saved.agentKey.startsWith("SHA256:"));
    await closeTab();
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
      const ratio = await js("devicePixelRatio");
      let box;
      // The window may still be settling after a simulated size.
      await until("desktop to fit", async () => { box = await desktopBox(); return Math.abs(box.pw * ratio - box.cw) < 2 && Math.abs(box.ph * ratio - box.ch) < 2 && (await goodPicture()); });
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

  /** Lends the clipboard to a test, then puts back what was on it. */
  const withClipboard = async (work) => {
    const helper = spawn("powershell", ["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", path.join(import.meta.dirname, "clipboard.ps1")], { stdio: ["pipe", "pipe", "inherit"] });
    let buffer = "";
    helper.stdout.on("data", (d) => (buffer += d));
    const reply = async () => {
      await until("clipboard helper", () => buffer.includes("\n"), 15000);
      const line = buffer.slice(0, buffer.indexOf("\n")).trim();
      buffer = buffer.slice(buffer.indexOf("\n") + 1);
      return line;
    };
    const ask = async (line) => {
      helper.stdin.write(line + "\n");
      const answer = await reply();
      if (answer === "error") throw new Error("the clipboard helper couldn't " + line.split(" ")[0]);
      return answer;
    };
    const getText = async () => Buffer.from(await ask("get"), "base64").toString();
    const refocus = () => js(`(() => { const c = document.querySelector(".session:not([hidden]) canvas"); c.blur(); c.focus(); })()`);
    // Whatever window is in front meanwhile.
    await cdp("Emulation.setFocusEmulationEnabled", { enabled: true });
    try {
      await reply();
      await work({ ask, getText, refocus });
    } finally {
      const ended = new Promise((r) => helper.on("exit", r));
      helper.stdin.end();
      await ended;
      await cdp("Emulation.setFocusEmulationEnabled", { enabled: false });
    }
  };

  await step("clipboard", async () => {
    if (!(await js(`!!document.querySelector(".session:not([hidden]) canvas")`))) await openDesktop("rdp");
    await withClipboard(async ({ ask, getText, refocus }) => {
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

      // Files. Explorer itself does the pasting on this side.
      const [here, there] = [path.join(out, "copied"), path.join(out, "pasted")];
      const base64 = (value) => Buffer.from(value).toString("base64");
      for (const folder of [here, there]) rmSync(folder, { recursive: true, force: true });
      mkdirSync(path.join(here, "Plans", "empty"), { recursive: true });
      mkdirSync(there);
      const bytes = Uint8Array.from({ length: 2_500_000 }, (_, i) => (i * 13) % 253);
      writeFileSync(path.join(here, "Plans", "large.bin"), bytes);
      writeFileSync(path.join(here, "note \u00e9.txt"), "short");
      const sum = (data) => data.reduce((total, b) => (Math.imul(total, 31) + b) >>> 0, 0);
      from = log.length;
      if ((await ask("setfiles " + base64([path.join(here, "Plans"), path.join(here, "note \u00e9.txt")].join("|")))) !== "ok") throw new Error("setfiles");
      await sleep(700);
      check("Clipboard: files copied here aren't offered before the desktop has the focus", !log.slice(from).includes("rdp clip offered"));
      await refocus();
      await until("files to arrive", () => log.slice(from).includes("rdp clip files done"), 20000);
      const sent = log.slice(from);
      check("Clipboard: files and folders copied here paste there", sent.includes(`"Plans\\\\large.bin" 2500000 sum ${sum(bytes)}`) && sent.includes(`".\\\\note \u00e9.txt" 5 sum ${sum(Buffer.from("short"))}`) && sent.includes('"Plans\\\\empty"'), sent.match(/rdp clip file .*/g)?.join("; "));

      from = log.length;
      await press("f", "KeyF", 70);
      await until("files on the clipboard", async () => (await ask("formats")).includes("FileGroupDescriptorW"));
      check("Clipboard: files copied there aren't fetched until they are pasted", !log.slice(from).includes("rdp clip read"));
      await refocus();
      await sleep(300);
      check("Clipboard: they aren't offered back", !log.slice(from).includes("rdp clip offered"));
      const began = Date.now();
      await ask("pastefiles " + base64(there));
      await until("pasted files", () => existsSync(path.join(there, "Reports", "big.bin")) && existsSync(path.join(there, "up \u00fc.txt")), 15000);
      const big = readFileSync(path.join(there, "Reports", "big.bin"));
      check("Clipboard: files and folders copied there paste into Explorer", big.length === 5_000_001 && big.every((b, i) => b === (i * 7) % 251), `${Date.now() - began} ms`);
      check("Clipboard: names that lead elsewhere are made safe", readdirSync(there).sort().join() === "Reports,_CON.txt,up \u00fc.txt", readdirSync(there).join());

      await press("c", "KeyC", 67);
      await until("text after files", async () => (await getText()).startsWith("from the server"));
      check("Clipboard: text still works after files", true);
      await press("f", "KeyF", 70);
      await until("files on the clipboard", async () => (await ask("formats")).includes("FileGroupDescriptorW"));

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
    });
  });

  const tabNames = () => js(`[...document.querySelectorAll(".tabs")].map((s) => [...s.querySelectorAll('[role="tab"]')].map((b) => b.textContent).join(","))`);
  const tabBox = (name) => js(`(() => { const b = [...document.querySelectorAll('[role="tab"]')].find((b) => b.textContent === ${JSON.stringify(name)})?.getBoundingClientRect(); return b && { x: b.x + b.width / 2, y: b.y + b.height / 2 }; })()`);
  const mouse = (type, x, y) => cdp("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });
  const dragTab = async (name, x, y, end = "drop") => {
    const from = await tabBox(name);
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", ...from });
    await mouse("mousePressed", from.x, from.y);
    for (const k of [0.1, 0.5, 1]) await mouse("mouseMoved", from.x + (x - from.x) * k, from.y + (y - from.y) * k);
    if (end === "drop") return mouse("mouseReleased", x, y);
  };
  const choose = async (name, item) => {
    const at = await tabBox(name);
    for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, ...at, button: "right", clickCount: 1 });
    await until("menu " + item, () => js(`(() => { const b = [...document.querySelectorAll(".menu button")].find((b) => b.textContent === ${JSON.stringify(item)}); b?.click(); return !!b; })()`));
  };
  const space = () => js(`(() => { const r = document.querySelector(".workspace").getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
  const signIns = () => (log.match(/ssh auth ok=true/g) ?? []).length + (log.match(/rdp initial/g) ?? []).length;

  await step("paste", () =>
    withClipboard(async ({ ask }) => {
      const copy = (value) => ask("set " + Buffer.from(value).toString("base64"));
      // By what the server got: it echoes mouse reports, which the terminal takes as "delete lines".
      const pastes = () => log.split('ssh typed "pasted here"').length - 1;
      const rightClick = async (modifiers = 0) => {
        const [x, y] = await js(`(() => { const r = document.querySelector(".session:not([hidden]) .xterm-screen").getBoundingClientRect(); return [r.x + 200, r.y + 100]; })()`);
        for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x, y, button: "right", clickCount: 1, modifiers });
      };
      await openNode("ssh");
      await until("shell", async () => {
        const asks = await dialog();
        if (asks.includes("Trust this server?")) await button("Trust and connect");
        if (asks.includes("Password for user")) await text("pass"), await press("Enter", "Enter", 13);
        return (await screen()).includes("SSH-READY");
      });
      await copy("pasted here");
      await rightClick();
      await until("paste", async () => (await screen()).includes("$ pasted here"));
      await text(" typed");
      await until("typing", async () => (await screen()).includes("$ pasted here typed"));
      check("Paste: right-click pastes once, and typing carries on", pastes() === 1);

      // The server echoes this, which turns on mouse reporting.
      await text("\u001b[?1000h");
      await until("mouse mode", () => js(`!!document.querySelector(".session:not([hidden]) .xterm.enable-mouse-events")`));
      await rightClick();
      await until("mouse report", () => /ssh typed "\\u\{1b\}\[M/.test(log));
      await sleep(300);
      check("Paste: a program that uses the mouse gets the click instead", pastes() === 1);
      await rightClick(8);
      await until("paste with Shift", () => pastes() === 2);
      check("Paste: Shift pastes even then", true);
      await js(`document.querySelector('.tab[data-active="true"] .close').click()`);
    }));

  await step("split", async () => {
    const before = signIns();
    const s = await space();
    // The page of the telnet session, to tell whether it was rebuilt.
    await click(...Object.values(await tabBox("Test Telnet")));
    await until("telnet", async () => (await screen()).includes("login: admin"));
    await dragTab("Test Telnet", s.x + s.w - 40, s.y + s.h / 2, "hold");
    await sleep(200); // The highlight slides into place.
    check("Split: dragging shows where the tab will go", await js(`(() => { const d = document.querySelector(".drop").getBoundingClientRect(); return Math.abs(d.width - ${s.w / 2}) < 3; })()`));
    await shot("8-dragging");
    await press("Escape", "Escape", 27);
    await mouse("mouseReleased", s.x + s.w - 40, s.y + s.h / 2);
    check("Split: Escape cancels a drag", (await tabNames()).length === 1);

    await dragTab("Test Telnet", s.x + s.w - 40, s.y + s.h / 2);
    await until("two panes", async () => (await tabNames()).length === 2);
    await text("X");
    await until("typing in the new pane", async () => (await screen()).includes("login: adminX"));
    check("Split: dropping at an edge makes a pane, session intact", true, (await tabNames()).join(" | "));

    await dragTab("Older RDP", s.x + s.w * 0.75, s.y + s.h - 30);
    await until("three panes", async () => (await tabNames()).length === 3);
    await until("desktop to fit its pane", async () => { const b = await desktopBox(); return Math.abs(b.cw - b.pw) < 2 && Math.abs(b.ch - b.ph) < 2 && b.pw < s.w * 0.6 && (await goodPicture()); });
    const old = await desktopBox();
    check("Split: a remote desktop resizes to its pane", true, `${old.cw}x${old.ch}`);
    await click(...Object.values(await tabBox("Via 1Password")));
    await text("typed left");
    await until("typing in the left pane", async () => (await screen()).includes("typed left"));
    await shot("9-split");

    const bar = await js(`(() => { const r = document.querySelector(".divider.row").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", ...bar });
    await mouse("mousePressed", bar.x, bar.y);
    for (const dx of [40, 120, 200]) await mouse("mouseMoved", bar.x + dx, bar.y);
    await mouse("mouseReleased", bar.x + 200, bar.y);
    await until("narrower desktop", async () => { const b = await desktopBox(); return Math.abs(b.pw - (old.pw - 200)) < 4 && Math.abs(b.cw - b.pw) < 2 && (await goodPicture()); });
    check("Split: dragging the divider resizes both sides", true);

    const right = await tabBox("Test Telnet");
    await dragTab("Older RDP", right.x - 30, right.y);
    await until("two panes again", async () => (await tabNames()).join("|").includes("Older RDP,Test Telnet"));
    check("Split: dropping on a tab strip joins that pane and empties close", (await tabNames()).length === 2, (await tabNames()).join(" | "));
    check("Split: nothing reconnected", signIns() === before);
  });

  await step("detach", async () => {
    const before = signIns();
    await click(...Object.values(await tabBox("Via 1Password")));
    const from = log.length;
    await choose("Via 1Password", "Move to new window");
    const sshWindow = await until("new window", () => newWindow());
    await until("terminal contents", async () => (await screen()).includes("typed left"));
    check("Detach: a terminal keeps its contents", (await screen()).includes("SSH-READY"));
    await until("focus", () => js(`document.activeElement?.tagName === "TEXTAREA"`));
    await text(" and here");
    await until("typing in the new window", async () => (await screen()).includes("typed left and here"));
    await until("terminal size", () => /ssh resize/.test(log.slice(from)));
    check("Detach: typing carries on in the new window", true);
    await shot("10-detached-ssh");

    // Move it back in the middle of a flood of output.
    await text("F");
    await until("flood under way", async () => (await screen()).includes("flood line"));
    await choose("Via 1Password", "Move to main window");
    ws = mainWindow;
    await until("flood to finish", async () => (await screen()).includes("FLOOD-DONE"), 30000);
    const lines = [...(await screen()).matchAll(/flood line (\d+) -{24}/g)].map((m) => Number(m[1]));
    check("Detach: moving back in the middle of heavy output loses nothing", lines.length > 10 && lines.at(-1) === 59999 && lines.every((n, i) => !i || n === lines[i - 1] + 1), `lines ${lines[0]} to ${lines.at(-1)}`);
    await until("empty window to close", async () => (await targets()).length === 1);
    check("Detach: the emptied window closes itself", sshWindow.readyState !== undefined);

    await dragTab("Older RDP", -80, 200);
    await until("RDP window", () => newWindow());
    await until("desktop in its window", async () => (await js(`!!document.querySelector("canvas")?.width`)) && (await desktopBox().then((b) => Math.abs(b.cw - b.pw) < 2 && Math.abs(b.ch - b.ph) < 2)) && (await goodPicture()));
    check("Detach: dragging a tab out of the window detaches a desktop", (await desktopBox()).cursor.includes("url("), JSON.stringify(await desktopBox()).slice(0, 110));
    const b = await desktopBox();
    await click(b.x + b.w * 0.7, b.y + b.h * 0.8);
    await until("click marker", async () => near(await pixel(0.69, 0.8), "0,0,0"));
    check("Detach: the mouse works there", true);
    await shot("11-detached-rdp");

    check("Detach: window is named after its tab", (await closeWindow("Older RDP")) === "True");
    ws = mainWindow;
    await until("tab to come back", async () => (await tabNames()).join().includes("Older RDP"));
    await until("picture back in the main window", goodPicture);
    check("Detach: closing that window brings the tab back, still connected", signIns() === before);
  });

  await step("look", () => testLook({ check, until, js, cdp, choose, dialog, button, shot, screen, newWindow, openNode, trustIfAsked, mainWindow, use: (window) => (ws = window) }));

  await step("sound", async () => {
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
    let from = log.length;
    await openDesktop("rdp", !mode);
    await until("sound", () => log.slice(from).includes("rdp sound ready"));
    check("Sound: only takes what it can play", log.slice(from).includes("rdp sound formats [8, 16]"), log.slice(from).match(/rdp sound formats .*/)?.[0]);
    // Notes what is played, and when.
    await js(`(() => {
      const start = AudioBufferSourceNode.prototype.start;
      window.played = [];
      AudioBufferSourceNode.prototype.start = function (at) {
        const b = this.buffer;
        window.played.push({ at, late: at < this.context.currentTime, rate: b.sampleRate, length: b.length, left: b.getChannelData(0)[7] * 32768, right: b.getChannelData(1)[7] * 32768 });
        return start.call(this, at);
      };
    })()`);
    await js(`document.querySelector(".session:not([hidden]) canvas").focus()`);
    await press("s", "KeyS", 83);
    await until("sound to play", async () => (await js("window.played.length")) === 10);
    const played = await js("window.played");
    check("Sound: plays what the server plays", played.every((p) => p.rate === 44100 && p.length === 2205 && p.left === 1 && p.right === -2), JSON.stringify(played[0]));
    const gaps = played.slice(1).map((p, i) => Math.round((p.at - played[i].at - 0.05) * 1000));
    check("Sound: without gaps", !played.some((p) => p.late) && gaps.every((g) => g === 0), `gaps in ms: ${gaps}`);
    await until("confirmation", () => log.slice(from).includes("rdp sound confirmed"));

    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
    await js(`document.getElementById("node-rdp").click()`);
    const setSound = async (value) => {
      await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
      await until("editor", async () => (await dialog()).includes("Play on this computer"));
      await js(`(() => { const s = [...document.querySelectorAll("dialog select")].find((s) => s.textContent.includes("Play on this computer")); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, ${JSON.stringify(value)}); s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
      await button("Save");
      await until("editor to close", async () => (await dialog()) === "");
    };
    await setSound("off");
    from = log.length;
    await openDesktop("rdp", true);
    await sleep(500);
    check("Sound: none is sent when it is off", !log.slice(from).includes("rdp sound"));
    await setSound("here");
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
  });

  await step("gateway", async () => {
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
    let from = log.length;
    const answer = async (label, value) => {
      await until(label, async () => (await dialog()).includes(label));
      await text(value);
      await press("Enter", "Enter", 13);
    };
    await openNode("gwrdp");
    await answer("Password for user", "pass");
    await answer("Password for gwuser", "gwpass");
    await until("gateway's certificate", async () => (await dialog()).includes("connected to 127.0.0.1:4443."));
    check("Gateway: asks about its certificate before signing in", !log.slice(from).includes("gateway sign-in"));
    await shot("45-gateway-trust");
    await button("Trust and connect");
    await until("server's certificate", async () => (await dialog()).includes("connected to inside.test:3390 through 127.0.0.1:4443."));
    check("Gateway: signs in with its own account", log.slice(from).includes("gateway sign-in ok=true") && log.slice(from).includes("gateway channel inside.test:3390"));
    await button("Trust and connect");
    await until("picture", goodPicture);
    const b = await desktopBox();
    from = log.length;
    await click(b.x + b.w * 0.7, b.y + b.h * 0.8);
    await until("click marker", async () => near(await pixel(0.69, 0.8), "0,0,0"));
    check("Gateway: the desktop works through it", true);
    await js(`document.querySelector('.tab[data-active="true"] .close').click()`);
    await until("the tunnel to close", () => log.slice(from).includes("gateway channel closed"));

    from = log.length;
    await openNode("gwsame");
    await answer("Password for user", "pass");
    await until("server's certificate", async () => (await dialog()).includes("connected to inside.test:3391 through"));
    await button("Trust and connect");
    await until("picture", goodPicture);
    check("Gateway: can use the server's sign-in", log.slice(from).includes("gateway sign-in ok=true"));

    await openNode("gwdenied");
    await answer("Password for user", "pass");
    await until("refusal", async () => (await notice()).includes("The gateway doesn't allow you to connect to denied.test."));
    await openNode("gwrdp");
    await answer("Password for user", "pass");
    await answer("Password for gwuser", "wrong");
    await until("refusal", async () => (await notice()).includes("didn't accept the sign-in"));
    check("Gateway: says why it can't connect", true);

    await js(`document.getElementById("node-gwrdp").click()`);
    await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
    await until("editor", async () => (await dialog()).includes("Gateway credentials"));
    check("Gateway: shows in the editor", await js(`[...document.querySelectorAll("dialog input")].some((i) => i.value === "127.0.0.1:4443")`));
    await shot("46-gateway-editor");
    await button("Cancel");
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
  });

  await step("folders", async () => {
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
    const root = path.join(out, "lend");
    const [own, look] = [path.join(root, "Transfer"), path.join(root, "Look only")];
    for (const dir of [own, look]) {
      mkdirSync(dir, { recursive: true });
      writeFileSync(path.join(dir, "hello.txt"), "hello from here");
    }
    writeFileSync(path.join(own, "old.txt"), "old");
    writeFileSync(path.join(root, "secret.txt"), "secret");
    const field = (n, value) => js(`(() => { const i = document.querySelectorAll('dialog input:not([type="checkbox"])')[${n}]; Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(i, ${JSON.stringify(value)}); i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    const openFolders = async () => {
      await js(`document.getElementById("node-rdp").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: 60, clientY: 200 }))`);
      await until("menu", () => js(`[...document.querySelectorAll('[role="menuitem"]')].some((b) => b.textContent === "Local folders")`));
      await js(`[...document.querySelectorAll('[role="menuitem"]')].find((b) => b.textContent === "Local folders").click()`);
      await until("dialog", async () => (await dialog()).includes("Add a folder"));
    };
    await openFolders();
    await button("Add a folder");
    await until("a field", () => js(`document.querySelectorAll('dialog input').length === 2`));
    await field(0, path.join(root, "nowhere"));
    await button("Save");
    await until("the reason", async () => (await dialog()).includes("isn't a folder on this computer"));
    check("Folders: only takes a folder that is there", true);
    await field(0, own);
    await button("Add a folder");
    await until("a field", () => js(`document.querySelectorAll('dialog input').length === 4`));
    await field(1, look);
    await js(`document.querySelectorAll('dialog input[type="checkbox"]')[1].click()`);
    await shot("47-folders");
    await button("Save");
    await until("dialog to close", async () => (await dialog()) === "");
    check("Folders: aren't saved with the connection", !readFileSync(path.join(dataDir, "connections.json"), "utf8").includes("Transfer"));

    let from = log.length;
    await openDesktop("rdp", !mode);
    await until("the drives", () => log.slice(from).includes("rdp drives [\""));
    await js(`document.querySelector(".session:not([hidden]) canvas").focus()`);
    await press("d", "KeyD", 68);
    await until("the server to use them", () => log.slice(from).includes("drives done"), 30000);
    const got = log.slice(from);
    const line = (start) => got.split("\n").find((l) => l.startsWith(start))?.slice(start.length).trim() ?? "nothing";
    // The first list, from before signing in, has none.
    const drives = got.match(/rdp drives (\[".*)/)?.[1].trim();
    check("Folders: show as drives", drives === '["Transfer", "Look only"]' && line("drive 1 is") === '"Transfer" free=true', drives);
    check("Folders: the server sees what is in them", line("drive 1 lists") === '["hello.txt", "old.txt"]' && line("drive 1 reads") === '"hello from here"', line("drive 1 lists"));
    check("Folders: nothing outside them can be opened", line("drive 1 opens \\..\\secret.txt") === "c0000033" && line("drive 1 opens \\hello.txt:stream") === "c0000033" && line("drive 1 opens \\missing.txt") === "c000000f", got.match(/drive 1 opens.*/g)?.join(" "));
    check("Folders: large files arrive whole", line("drive 1 large file").startsWith("same=true") && statSync(path.join(own, "renamed.bin")).size === 3000001, line("drive 1 large file"));
    check("Folders: the server can make, rename and delete", existsSync(path.join(own, "Made here")) && !existsSync(path.join(own, "old.txt")) && !existsSync(path.join(own, "new.bin")));
    check("Folders: read-only ones stay as they are", line("drive 2 creates") === "c0000022" && line("drive 2 reads") === '"hello from here"' && readdirSync(look).length === 1, line("drive 2 creates"));
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);

    // As if someone else changed the address in a shared folder, and the other folder is gone.
    const file = path.join(dataDir, "folders.json");
    const stored = JSON.parse(readFileSync(file, "utf8"));
    stored.rdp.server = "elsewhere:3389";
    writeFileSync(file, JSON.stringify(stored));
    from = log.length;
    await openNode("rdp");
    await until("the question", async () => (await dialog()).includes("now goes to 127.0.0.1:3390"));
    await shot("48-folders-other-server");
    await button("Don't share");
    await until("password prompt", async () => (await dialog()).includes("Password for user"));
    await text("pass");
    await press("Enter", "Enter", 13);
    await until("picture", goodPicture);
    await sleep(500);
    check("Folders: asks before sharing them with another server", !/rdp drives \["/.test(log.slice(from)));
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
    await openFolders();
    await button("Remove");
    await until("one less", () => js(`document.querySelectorAll('dialog input').length === 2`));
    await button("Remove");
    await until("none", () => js(`document.querySelectorAll('dialog input').length === 0`));
    await button("Save");
    await until("dialog to close", async () => (await dialog()) === "");
    check("Folders: can be taken back", Object.keys(JSON.parse(readFileSync(file, "utf8"))).length === 0);
  });

  await step("monitors", async () => {
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
    await openDesktop("rdp", !mode);
    const desktops = signIns();
    const small = await desktopBox();
    const inFull = (w, h) => until(`a desktop of ${w} by ${h}`, async () => {
      const b = await js(`!!document.querySelector("canvas")?.width`) && (await desktopBox());
      return b && b.cw === w && b.ch === h && (await goodPicture());
    });
    const barShown = () => js(`getComputedStyle(document.querySelector(".full-bar > div")).visibility === "visible"`);
    const leave = () => js(`[...document.querySelectorAll(".full-bar button")].find((b) => b.textContent === "Leave full screen").click()`);
    const back = async () => {
      ws = mainWindow;
      await until("the tab to come back", async () => (await tabNames()).join() !== "" && (await targets()).length === 1);
    };

    let from = log.length;
    await choose("Test RDP", "Full screen on all displays");
    await until("full screen", () => newWindow());
    await inFull(1800, 700);
    check("Displays: the server learns how they are arranged", log.slice(from).includes("rdp monitors [((0, 0), (1000, 700), 100), ((1000, 50), (800, 600), 150)]"), log.slice(from).match(/rdp monitors.*/)?.[0]);
    const place = await js(`({ x: screenX * devicePixelRatio, y: screenY * devicePixelRatio, w: innerWidth * devicePixelRatio, h: innerHeight * devicePixelRatio, strips: document.querySelectorAll(".tabs").length })`);
    check("Displays: one window covers them all, with nothing else in it", Math.abs(place.x - 200) < 2 && Math.abs(place.y - 100) < 2 && Math.abs(place.w - 1800) < 2 && Math.abs(place.h - 700) < 2 && !place.strips, JSON.stringify(place));
    const middle = await js(`(() => { const r = document.querySelector(".full-bar > div").getBoundingClientRect(); return (r.x + r.width / 2) * devicePixelRatio; })()`);
    check("Displays: the bar is on the main one, not between them", (await barShown()) && Math.abs(middle - 500) < 2, String(middle));
    await shot("49-all-displays");
    await until("the bar to hide", async () => !(await barShown()));
    let b = await desktopBox();
    await click(b.x + b.w * 0.9, b.y + b.h * 0.8);
    await until("click marker", async () => near(await pixel(0.895, 0.8), "0,0,0"));
    check("Displays: the mouse works on the second one", true);
    await cdp("Input.dispatchMouseEvent", { type: "mouseMoved", x: 500 / (await js("devicePixelRatio")), y: 1 });
    await until("the bar to come back", barShown);
    await leave();
    await back();
    await inFull(small.cw, small.ch);
    check("Displays: leaving gives the tab back, still connected", signIns() === desktops && (await tabNames()).join() === "Test RDP");

    await js(`document.querySelector(".show-full").click()`);
    await until("full screen", () => newWindow());
    await inFull(1000, 700);
    // Ctrl+Alt+Break.
    for (const type of ["rawKeyDown", "keyUp"]) await cdp("Input.dispatchKeyEvent", { type, key: "Cancel", code: "Pause", windowsVirtualKeyCode: 3, modifiers: 3 }).catch(() => {});
    await back();
    await inFull(small.cw, small.ch);
    check("Displays: one can be filled too, and left with the keyboard", signIns() === desktops);
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);

    await openDesktop("old", !mode);
    from = log.length;
    await choose("Older RDP", "Full screen on all displays");
    await until("full screen", () => newWindow());
    await inFull(1800, 700);
    check("Displays: a server that takes only one gets a single large one", log.slice(from).includes("rdp monitors [((0, 0), (1800, 700), 100)]"), log.slice(from).match(/rdp monitors.*/)?.[0]);
    await leave();
    await back();
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);

    const link = await unsteadyLink(3393, 3390);
    from = log.length;
    await openNode("everywhere");
    await until("password prompt", async () => (await dialog()).includes("Password for user"));
    await text("pass");
    await press("Enter", "Enter", 13);
    await until("trust prompt", async () => (await dialog()).includes("Trust this server?"));
    await button("Trust and connect");
    await until("full screen", () => newWindow());
    await inFull(1800, 700);
    check("Displays: a connection can open on all of them", log.slice(from).includes("rdp initial DesktopSize { width: 1800, height: 700 }") && !log.slice(from).includes("rdp resize"), log.slice(from).match(/rdp initial.*/)?.[0]);
    await link.down();
    await until("notice", async () => (await notice()).includes("Reconnecting"));
    const at = await js(`(() => { const r = document.querySelector(".notice").getBoundingClientRect(); return [r.x + r.width / 2, r.bottom].map((n) => Math.round(n * devicePixelRatio)); })()`);
    check("Displays: messages are on the main one", Math.abs(at[0] - 500) < 3 && at[1] < 700, at.join());
    await shot("50-displays-dropped");
    await js(`[...document.querySelectorAll(".notice button")].find((b) => b.textContent === "Stop").click()`);
    await back();
    await until("the end", async () => (await notice()).includes("Reconnect"));
    check("Displays: a session that ends leaves full screen", true);
    await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
  });

  // Only when asked for: it covers everything on the displays of this computer for a moment.
  if (mode === "real-displays") await step("real-displays", async () => {
    await openDesktop("rdp");
    const all = await js(`window.__TAURI_INTERNALS__.invoke("displays")`);
    console.log(JSON.stringify(all));
    const [x, y] = ["x", "y"].map((k) => Math.min(...all.map((d) => d[k])));
    const [w, h] = [Math.max(...all.map((d) => d.x + d.width)) - x, Math.max(...all.map((d) => d.y + d.height)) - y];
    await choose("Test RDP", all.length > 1 ? "Full screen on all displays" : "Full screen");
    await until("full screen", () => newWindow());
    const ready = () => js(`(() => { const c = document.querySelector("canvas"); return !!c && c.width === ${w} && c.height === ${h}; })()`);
    // A point on each display, and which colour that part of the desktop has.
    const points = all.map((d) => [(d.x - x + d.width * 0.9) / w, (d.y - y + d.height * 0.9) / h]);
    const drawn = async () => {
      for (const [fx, fy] of points) if (!near(await pixel(fx, fy), COLOURS[(fx >= 0.5) + 2 * (fy >= 0.5)])) return false;
      return true;
    };
    const began = Date.now();
    const good = await until("the whole desktop", async () => (await ready()) && (await drawn()), 20000).catch(() => false);
    const took = Date.now() - began;
    await sleep(700);
    const found = await new Promise((done) => spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(import.meta.dirname, "window-place.ps1"), child.pid, "Test RDP"]).stdout.on("data", (d) => done(String(d).trim())));
    const b = await desktopBox();
    await js(`[...document.querySelectorAll(".full-bar button")].find((b) => b.textContent === "Leave full screen").click()`);
    check("Real displays: the window covers them", found.startsWith(`${x},${y},${w},${h} `), found);
    check("Real displays: nothing of the taskbar is above it", found.endsWith("above: 0"), found);
    check("Real displays: the desktop fills it, with a picture on each", good && b.cw === w && b.ch === h, `${b.cw} by ${b.ch}, ${took} ms`);
    console.log(log.match(/rdp monitors.*/g)?.join("\n"));
    ws = mainWindow;
  });

  await step("clipboard-end", async () => {
    await withClipboard(async ({ ask }) => {
      await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
      await openDesktop("rdp", true);
      const files = async () => (await ask("formats")).includes("FileGroupDescriptorW");
      await press("f", "KeyF", 70);
      await until("files on the clipboard", files);
      await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
      await until("files to go", async () => !(await files()));
      check("Clipboard: files of a closed session leave the clipboard", true);
    });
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
  await step("import", async () => {
    const choose = async (...files) => {
      const { result } = await cdp("Runtime.evaluate", { expression: 'document.querySelector("input[type=file]")' });
      await cdp("DOM.setFileInputFiles", { objectId: result.objectId, files });
    };
    const saved = () => JSON.parse(readFileSync(path.join(dataDir, "connections.json"), "utf8")).nodes;
    const before = saved().length;
    const rdp = path.join(out, "Accounts PC.rdp");
    writeFileSync(rdp, Buffer.from("\ufefffull address:s:127.0.0.1:3391\r\nusername:s:user\r\n", "utf16le"));
    const broken = path.join(out, "locked.rtsz");
    writeFileSync(broken, Buffer.from([7, 1, 200, 3]));
    await choose(broken);
    await until("refusal", async () => (await dialog()).includes("Nothing to import") && (await dialog()).includes("encrypted"));
    await button("OK");
    await until("dialog to go", async () => (await dialog()) === "");
    check("Import: an encrypted document is explained", saved().length === before);

    for (const name of ["sample.rdm", "sample.json"]) {
      await choose(fileURLToPath(new URL("import/" + name, import.meta.url)));
      await until("preview", async () => (await dialog()).includes("Import 7 connections in 2 folders"));
      const preview = await dialog();
      check("Import: reads " + name + " from Remote Desktop Manager", ["linux.example.test", "10.0.0.3", "port 65535"].every((t) => preview.includes(t)));
      if (name === "sample.rdm") await shot("35-import-rdm");
      await button("Cancel");
      await until("dialog to go", async () => (await dialog()) === "");
    }

    await choose(fileURLToPath(new URL("import/sample.rtsz", import.meta.url)), rdp, broken);
    await until("preview", async () => (await dialog()).includes("Import 6 connections in 2 folders"));
    const preview = await dialog();
    check("Import: shows what it found and what it left out first", preview.includes("Accounts PC") && preview.includes("v.example.test") && preview.includes("1 template") && preview.includes("locked.rtsz") && saved().length === before);
    await shot("12-import");
    await js(`(() => { const s = document.querySelector("dialog select"); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, "lab"); s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
    await button("Import");
    await until("import to finish", async () => (await dialog()) === "");
    const nodes = saved();
    const named = (name) => nodes.find((n) => n.name === name);
    check("Import: keeps folders and puts them where asked", nodes.length === before + 8 && named("Vnc").kind === "vnc" && named("Sample plain").parentId === "lab" && named("DC1").parentId === named("Servers & more").id && named("Accounts PC").parentId === "lab");
    await shot("13-imported");
    await openNode(named("Accounts PC").id);
    await until("password prompt", async () => (await dialog()).includes("Password for user"));
    await press("Escape", "Escape", 27);
    check("Import: an imported connection opens and knows its user", true);
  });

  await step("menus", async () => {
    const items = () => js(`[...document.querySelectorAll(".menu button")].map((b) => b.textContent).join()`);
    const pick = (item) => js(`[...document.querySelectorAll(".menu button")].find((b) => b.textContent === ${JSON.stringify(item)}).click()`);
    const centre = (selector) => js(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
    const rightClick = async (id) => {
      const [x, y] = await centre("#node-" + id);
      for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, x, y, button: "right", clickCount: 1 });
      await until("menu", items);
    };
    const plus = await centre('.toolbar button[aria-label="Add"]');
    const gear = await centre('.toolbar button[aria-label="Import, tasks and appearance"]');
    check("Menus: the plus is to the left of the gear", plus[0] < gear[0] && plus[1] === gear[1]);
    await click(...plus);
    await until("plus menu", items);
    check("Menus: the plus holds new connection and new folder", (await items()) === "New connection,New folder,New shared folder,Open shared folder");
    await shot("30-plus");
    await click(...gear);
    await until("gear menu", async () => (await items()).includes("Import"));
    check("Menus: the gear takes over, and holds import, tasks and appearance", /^Import from Royal TS, RDM or \.rdp,Tasks,Appearance(,Lock Bitwarden)?$/.test(await items()), await items());
    await shot("14-gear");
    await click(...gear);
    await until("menu to close", async () => (await items()) === "");
    check("Menus: the gear closes its menu again", true);
    await click(...plus);
    await until("plus menu", items);
    await pick("New folder");
    await until("editor", async () => (await dialog()).includes("New folder"));
    check("Menus: the plus opens the editor for a folder", true);
    await button("Cancel");
    await until("editor to close", async () => (await dialog()) === "");

    await rightClick("lab");
    check("Menus: right-clicking a folder", (await items()) === "New connection,New folder,Share with others,Edit,Delete");
    await press("Escape", "Escape", 27);
    await until("menu to close", async () => (await items()) === "");
    await rightClick("tel");
    check("Menus: right-clicking a connection", (await items()) === "Connect,Edit,Delete");
    await shot("15-right-click");
    await pick("Edit");
    await until("editor", async () => (await js(`[...document.querySelectorAll("dialog input")].some((i) => i.value === "Test Telnet")`)));
    await button("Cancel");
    await until("editor to close", async () => (await dialog()) === "");
    await rightClick("tel");
    await pick("Delete");
    await until("question", async () => (await dialog()).includes('Delete "Test Telnet"?'));
    await button("Cancel");
    await until("question to close", async () => (await dialog()) === "");
    await rightClick("tel");
    await pick("Connect");
    await until("banner", async () => (await screen()).includes("TELNET-READY"));
    await js(`document.querySelector('.tab[data-active="true"] .close').click()`);
    check("Menus: connect, edit and delete act on the clicked connection", true);
  });

  const pressNotice = (label) => js(`[...document.querySelectorAll(".session:not([hidden]) .notice button")].find((b) => b.textContent === ${JSON.stringify(label)}).click()`);
  const count = (pattern) => (log.match(pattern) ?? []).length;

  await step("reconnect-ssh", async () => {
    const link = await unsteadyLink(2322, 2222);
    await openNode("dropssh");
    await trustThenPassword("pass");
    await until("shell", async () => (await screen()).includes("SSH-READY"));
    await text("before");
    await until("echo", async () => (await screen()).includes("$ before"));
    let signedIn = count(/ssh auth ok=true/g);
    await link.down();
    await until("notice", async () => /connection was lost.*Reconnecting in \d+ s/s.test(await notice()));
    check("Reconnect: a dropped connection says so and counts down", true, (await notice()).split("\n")[0]);
    await shot("16-waiting");
    await text("LOST");
    // Long enough for a try that fails.
    await until("a failed try", async () => (await notice()).includes("Couldn't connect"), 8000);
    await link.up();
    await pressNotice("Reconnect now");
    await until("shell again", async () => (await notice()) === "" && ((await screen()).match(/SSH-READY/g) ?? []).length === 2);
    check("Reconnect: signs in again without asking, and keeps what was on screen", count(/ssh auth ok=true/g) === signedIn + 1 && (await dialog()) === "" && (await screen()).includes("$ before"));
    await text("after");
    await until("echo", async () => (await screen()).includes("$ after"));
    check("Reconnect: nothing typed while it was down reaches the new session", !(await screen()).includes("LOST"));

    // Take the tab to another window while it waits.
    signedIn = count(/ssh auth ok=true/g);
    await link.down();
    await until("notice", async () => (await notice()).includes("Reconnecting"));
    await choose("Unsteady SSH", "Move to new window");
    await until("window", () => newWindow());
    await until("notice there", async () => (await notice()).includes("Reconnecting"));
    await link.up();
    await until("it to reconnect by itself", async () => (await notice()) === "" && ((await screen()).match(/SSH-READY/g) ?? []).length === 3, 20000);
    await text("moved");
    await until("echo", async () => (await screen()).includes("$ moved"));
    check("Reconnect: carries on in another window", count(/ssh auth ok=true/g) === signedIn + 1);

    await link.down();
    await until("notice", async () => (await notice()).includes("Reconnecting"));
    await pressNotice("Stop");
    await until("ended", async () => (await notice()).includes("Session ended"));
    check("Reconnect: Stop ends it", true);
    await js(`document.querySelector(".tab .close").click()`).catch(() => {});
    ws = mainWindow;
    await until("window to close", async () => (await targets()).length === 1);
  });

  await step("reconnect-rdp", async () => {
    const link = await unsteadyLink(3392, 3391);
    await openDesktop("droprdp");
    const desktops = count(/rdp initial/g);
    await link.down();
    await until("notice", async () => (await notice()).includes("Reconnecting"));
    const b = await desktopBox();
    const from = log.length;
    await click(b.x + b.w * 0.7, b.y + b.h * 0.8);
    await link.up();
    await until("desktop again", async () => count(/rdp initial/g) > desktops && (await notice()) === "" && (await goodPicture()), 20000);
    check("Reconnect: a remote desktop comes back by itself", (await dialog()) === "");
    await sleep(200);
    check("Reconnect: clicks made while it was down are dropped", !/rdp mouse .*(Down|LEFT|Pressed)/i.test(log.slice(from)));
    await click(b.x + b.w * 0.7, b.y + b.h * 0.8);
    await until("click marker", async () => near(await pixel(0.69, 0.8), "0,0,0"));
    check("Reconnect: the mouse works again", /rdp mouse .*(Down|LEFT|Pressed)/i.test(log.slice(from)));
    await js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  });

  await step("quick-connect", async () => {
    await js(`document.querySelector('input[type="search"]').focus()`);
    await text("user@127.0.0.1:2222");
    const offered = () => js(`[...document.querySelectorAll(".quick button")].map((b) => b.innerText.replace(/\\s+/g, " ").trim()).join()`);
    await until("choices", offered);
    check("Quick connect: offers each protocol", (await offered()) === "RDP user@127.0.0.1 port 2222,SSH user@127.0.0.1 port 2222,TEL user@127.0.0.1 port 2222,VNC user@127.0.0.1 port 2222", await offered());
    await shot("17-quick");
    await js(`document.querySelectorAll(".quick button")[1].click()`);
    await until("password prompt", async () => (await dialog()).includes("Password for user"));
    await text("pass");
    await press("Enter", "Enter", 13);
    await until("shell", async () => (await screen()).includes("SSH-READY"));
    const saved = () => JSON.parse(readFileSync(path.join(dataDir, "connections.json"), "utf8")).nodes;
    check("Quick connect: connects without saving anything", !saved().some((n) => n.name === "user@127.0.0.1"));

    await choose("user@127.0.0.1", "Save connection");
    await until("editor", async () => (await dialog()).includes("New connection"));
    await button("Save");
    await until("saved", async () => (await dialog()) === "");
    const node = saved().find((n) => n.name === "user@127.0.0.1");
    check("Quick connect: can be saved from its tab", node?.kind === "ssh" && node.port === 2222 && node.credential.username === "user" && !JSON.stringify(saved()).includes('"pass"'));
    await js(`document.querySelector('.tab[data-active="true"] .close').click()`);

    // The last protocol used comes first next time, so Enter is enough.
    await js(`document.querySelector('input[type="search"]').focus()`);
    await text("localhost:2222");
    await until("choices", offered);
    await press("Enter", "Enter", 13);
    await until("user prompt", async () => (await dialog()).includes("User name"));
    check("Quick connect: Enter uses the last protocol and asks who to sign in as", true);
    await press("Escape", "Escape", 27);
    await until("cancelled", async () => (await notice()).includes("Cancelled"));
    await js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  });

  await step("tasks", () =>
    testTasks({
      check, until, sleep, js, cdp, text, button, dialog, screen, notice, shot, openNode, choose, newWindow, unsteadyLink, mainWindow,
      use: (socket) => (ws = socket),
      logged: (from) => log.slice(from),
      documentFile: path.join(dataDir, "connections.json"),
      onlyMainWindow: async () => (await targets()).length === 1,
    }));

  await step("broadcast", () =>
    testBroadcast({
      check, until, sleep, js, text, button, dialog, screen, shot, openNode, choose, dragTab, tabBox, click, space, newWindow, unsteadyLink, mainWindow,
      use: (socket) => (ws = socket),
      logged: (from) => log.slice(from),
      onlyMainWindow: async () => (await targets()).length === 1,
    }));

  await step("jump", () => testJump({ check, until, js, text, press, button, dialog, screen, notice, shot, openNode, goodPicture, desktopBox, unsteadyLink, logged: (from) => log.slice(from) }));

  await step("vnc", () =>
    testVnc({
      check, until, sleep, js, text, press, click, cdp, button, dialog, notice, shot, openNode, choose, newWindow, unsteadyLink, withClipboard, quadrants, goodPicture, pixel, near, desktopBox, timeDesktop, mainWindow,
      use: (socket) => (ws = socket),
      logged: (from) => log.slice(from),
      onlyMainWindow: async () => (await targets()).length === 1,
    }));

  await step("serial", () =>
    testSerial({
      check, until, js, text, press, button, dialog, screen, notice, shot, openNode,
      logged: (from) => log.slice(from),
      documentFile: path.join(dataDir, "connections.json"),
    }));

  await step("manage", () =>
    testManage({
      check, until, sleep, js, text, press, button, dialog, screen, notice, shot, openNode, choose, tabNames, newWindow, closeWindow, mainWindow, unsteadyLink, trustIfAsked,
      use: (socket) => (ws = socket),
      logged: (from) => log.slice(from),
      logFile: path.join(out, "manage.log"),
    }));

  await step("web", () =>
    testWeb({
      check, until, sleep, js, text, press, click, button, dialog, notice, shot, openNode, choose, tabNames, newWindow, closeWindow, mainWindow, targets, unsteadyLink, trustIfAsked,
      use: (socket) => (ws = socket),
      logged: (from) => log.slice(from),
      documentFile: path.join(dataDir, "connections.json"),
    }));

  await step("tunnels", () =>
    testTunnels({
      check, until, js, text, button, dialog, screen, notice, shot, openNode, choose, newWindow, unsteadyLink, mainWindow,
      use: (socket) => (ws = socket),
      documentFile: path.join(dataDir, "connections.json"),
      onlyMainWindow: async () => (await targets()).length === 1,
    }));

  await step("files", () =>
    testFiles({ check, until, js, text, press, button, dialog, screen, notice, shot, openNode, choose, newWindow, unsteadyLink, places, mainWindow, targets, use: (socket) => (ws = socket) }));

  await step("shared", () =>
    testShared({
      check, until, sleep, js, text, press, cdp, button, dialog, screen, shot, openNode, mainWindow, out,
      use: (socket) => (ws = socket),
      documentFile: path.join(dataDir, "connections.json"),
      /** Another copy of the app, as another person on another computer has it. */
      launch: async (data, user) => {
        const other = start(data, { USERNAME: user, USER: user });
        others.push(other);
        const socket = await until("other app", () => newWindow(data).catch(() => null), 15000);
        // Menus close when their window loses the focus, and only one of the two can have it.
        await cdp("Emulation.setFocusEmulationEnabled", { enabled: true });
        await until("its list", () => js(`!!document.querySelector(".tree")`));
        return { socket, kill: () => other.kill() };
      },
    }));

  await step("quit", async () => {
    await openNode("tel");
    await until("banner", async () => (await screen()).includes("TELNET-READY"));
    await choose("Test Telnet", "Move to new window");
    await until("window", () => newWindow());
    await until("contents", async () => (await screen()).includes("TELNET-READY"));
    ws = mainWindow;
    await closeWindow("Gangway Remote");
    await until("question", async () => (await dialog()).includes("The other window closes too"));
    await button("Cancel");
    await until("dialog to go", async () => (await dialog()) === "");
    check("Quit: asks before closing other windows", (await js("innerWidth")) > 0);
    await closeWindow("Gangway Remote");
    await until("dialog", async () => (await dialog()).includes("Close Gangway Remote?"));
    const exited = new Promise((r) => child.once("exit", () => r(true)));
    button("Close all").catch(() => {});
    check("Quit: closes everything", await Promise.race([exited, sleep(8000)]));
  });
  check("No errors in the UI console", errors.length === 0, errors.slice(0, 3).join(" | "));
} catch (e) {
  check("run", false, e.message);
} finally {
  for (const other of others) other.kill();
  child.kill();
  server.kill();
  writeFileSync(path.join(out, "servers.log"), log);
  console.log(`${results.filter(Boolean).length}/${results.length} passed`);
  process.exit(results.every(Boolean) ? 0 : 1);
}
