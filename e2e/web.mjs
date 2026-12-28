// Web pages in tabs, against two small sites. Used by run.mjs.
import { readFileSync } from "node:fs";
import http from "node:http";

const SITE = "http://127.0.0.1:8471";
const OTHER = "http://127.0.0.1:8472";
const op = { mode: "onepassword", username: "op://Servers/Test box/username", domain: "", passwordRef: "op://Servers/Test box/password", privateKey: "" };
const node = (id, name, host, credential, more) => ({ id, parentId: null, name, kind: "web", host, port: null, credential, notes: "", ...more });
const inherit = { mode: "inherit", username: "", domain: "", passwordRef: "", privateKey: "" };

export const WEB_NODES = [
  node("webstore", "Storage", SITE + "/", op),
  node("webjump", "Behind the bastion", SITE + "/", inherit, { parentId: "site" }),
];

const PAGE = (path) => `<!doctype html><title>Site ${path}</title><h1>Page ${path}</h1>
<input type="search" name="q">
<form action="/signed-in"><input name="login"><input type="password" name="pw"><button>Sign in</button></form>
<a id="new" href="/second" target="_blank">Second</a>`;

export async function testWeb({ check, until, sleep, js, text, press, click, button, dialog, notice, shot, openNode, choose, tabNames, newWindow, closeWindow, mainWindow, use, targets, documentFile }) {
  const visits = [];
  const serve = (port) => {
    const server = http.createServer((request, response) => {
      visits.push(port + request.url);
      response.setHeader("content-type", "text/html").end(PAGE(request.url));
    });
    return new Promise((done) => server.listen(port, "127.0.0.1", () => done(server)));
  };
  const servers = [await serve(8471), await serve(8472)];

  const web = () => targets("web").catch(() => []);
  /** Runs something in the web page with this address. */
  const inPage = async (url, expression) => {
    const target = (await web()).find((t) => t.url === url);
    if (!target) return undefined;
    const socket = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((r, j) => ((socket.onopen = r), (socket.onerror = j)));
    const answer = new Promise((r) => (socket.onmessage = (m) => r(JSON.parse(m.data))));
    socket.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression, returnByValue: true, awaitPromise: true, userGesture: true } }));
    const { result } = await answer;
    socket.close();
    return result?.result?.value;
  };
  const shown = (url) => inPage(url, "document.visibilityState");
  const address = () => js(`document.querySelector(".session:not([hidden]) .address input")?.value`);
  const message = () => js(`document.querySelector(".session:not([hidden]) .message")?.innerText ?? ""`);
  const bar = (label) => js(`(() => { const b = [...document.querySelectorAll(".session:not([hidden]) .address button")].find((b) => (b.getAttribute("aria-label") ?? b.textContent) === ${JSON.stringify(label)}); b?.click(); return !!b; })()`);
  const area = () => js(`(() => { const r = document.querySelector(".session:not([hidden]) .page").getBoundingClientRect(); return { w: r.width, h: r.height }; })()`);
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const size = (url) => inPage(url, "[innerWidth, innerHeight]");
  const fits = async (url) => {
    const [a, b] = [await area(), await size(url)];
    return !!b && Math.abs(a.w - b[0]) <= 1 && Math.abs(a.h - b[1]) <= 1;
  };
  const values = (url) => inPage(url, `[...document.querySelectorAll("input")].map((i) => i.value).join("|")`);
  const HOME = SITE + "/";

  try {
    await openNode("webstore");
    await until("page", async () => (await shown(HOME)) === "visible" && (await fits(HOME)), 20000);
    check("Web: a page opens in its tab and fills it", true, (await size(HOME)).join("x"));
    const corner = await js(`(() => { const r = document.querySelector(".session:not([hidden]) .page").getBoundingClientRect(); return [screenX + r.x, screenY + r.y]; })()`);
    const at = await inPage(HOME, "[screenX, screenY]");
    check("Web: the page is where its tab is", corner.every((v, i) => Math.abs(v - at[i]) <= 2), `${corner} and ${at}`);
    check("Web: a page can't reach the app", (await inPage(HOME, `[typeof __TAURI__, typeof __TAURI_INTERNALS__, typeof __TAURI_IPC__].join()`)) === "undefined,undefined,undefined");
    await until("keyboard in the page", () => inPage(HOME, "document.hasFocus()"));
    check("Web: the page gets the keyboard", true);

    await until("fill button", () => bar("Fill sign-in"));
    await until("filled", async () => (await message()).includes("Filled in"));
    check("Web: fills in the sign-in from 1Password and leaves sending it to you", (await values(HOME)) === "|user|pass" && !visits.some((v) => v.includes("signed-in")), await message());
    await shot("36-web");

    // Another site, by way of the address.
    await js(`document.querySelector(".session:not([hidden]) .address input").focus()`);
    await sleep(150);
    await text(OTHER + "/");
    await press("Enter", "Enter", 13);
    await until("other site", async () => (await address()) === OTHER + "/" && (await shown(OTHER + "/")) === "visible");
    await bar("Fill sign-in");
    await until("refusal", async () => (await message()).includes("this page is from " + OTHER));
    check("Web: a sign-in isn't filled in on another site", (await values(OTHER + "/")) === "||", await message());
    await bar("Back");
    await until("back", async () => (await address()) === HOME);
    check("Web: the address and Back work", true);

    // A menu can only be seen if the page makes way.
    const tab = await js(`(() => { const b = document.querySelector('.tab[data-active="true"] [role="tab"]'); const r = b.getBoundingClientRect(); b.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: r.x + 20, clientY: r.y + 20 })); return !!b; })()`);
    await until("page to hide", async () => tab && (await shown(HOME)) === "hidden");
    await press("Escape", "Escape", 27);
    await until("page to return", async () => (await shown(HOME)) === "visible");
    check("Web: makes way for a menu, and comes back", true);
    await js(`document.querySelector('.toolbar button[aria-label="Add"]').click()`);
    await until("menu", () => js(`(() => { const b = [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "New connection"); b?.click(); return !!b; })()`));
    await until("editor", async () => (await dialog()).includes("New connection") && (await shown(HOME)) === "hidden");
    await js(`[...document.querySelectorAll(".segments label")].find((l) => l.textContent.trim() === "Web").click()`);
    await until("web fields", async () => (await dialog()).includes("Address"));
    // It starts in the folder that is selected, which can have a jump host.
    await js(`(() => { const s = [...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === "Folder").querySelector("select"); s.value = ""; s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
    check("Web: the editor asks only for what a page has", !/Host name|Port|Jump host|Reconnect|clipboard|SSH key/.test(await dialog()));
    await shot("37-web-editor");
    const address1 = `[...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === "Address").querySelector("input")`;
    const type = async (value) => js(`(() => { const i = ${address1}; Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(i, ${JSON.stringify(value)}); i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    await type("https://me:secret@nas.test");
    await button("Save");
    await until("refusal", async () => (await dialog()).includes("Leave the password out"));
    await type("nas.test:5001");
    await button("Save");
    await until("saved", async () => (await dialog()) === "");
    const saved = readFileSync(documentFile, "utf8");
    const nas = JSON.parse(saved).nodes.find((n) => n.name === "nas.test:5001");
    check("Web: saves the whole address, and never a password in it", nas?.kind === "web" && nas.host === "https://nas.test:5001" && !saved.includes("secret"));

    // Links that open a window.
    await inPage(HOME, `document.getElementById("new").click()`);
    await until("new tab", async () => (await address()) === SITE + "/second" && (await shown(SITE + "/second")) === "visible" && (await shown(HOME)) === "hidden");
    check("Web: a link for a new window opens a tab", (await tabNames()).join().endsWith("Storage,127.0.0.1:8471/second"), (await tabNames()).join());
    check("Web: a page without a saved sign-in has no button for it", !(await bar("Fill sign-in")));
    await closeTab();
    await until("page to go", async () => (await web()).every((t) => t.url !== SITE + "/second"));
    await until("first page again", async () => (await shown(HOME)) === "visible");
    check("Web: closing a tab closes its page", true);

    // To another window and back, without loading again.
    await inPage(HOME, `document.querySelector("[name=q]").value = "kept"`);
    const before = visits.length;
    await choose("Storage", "Move to new window");
    await until("window", () => newWindow());
    await until("page there", async () => (await shown(HOME)) === "visible" && (await address()) === HOME && (await fits(HOME)));
    check("Web: moves to another window as it is", (await values(HOME)).startsWith("kept|") && visits.length === before);
    await shot("38-web-window");
    await closeWindow("Storage");
    use(mainWindow);
    await until("page back", async () => (await tabNames()).join().includes("Storage") && (await shown(HOME)) === "visible" && (await fits(HOME)));
    check("Web: closing that window brings it back, still open", (await values(HOME)).startsWith("kept|") && visits.length === before);
    await closeTab();
    await until("no pages", async () => !(await web()).length);

    await openNode("webjump");
    await until("reason", async () => (await notice()).includes("can't go through a jump host yet"));
    check("Web: says that a jump host can't be used, instead of going around it", visits.length === before, (await notice()).split("\n")[0]);
    await closeTab();

    await js(`document.querySelector('input[type="search"]').focus()`);
    await text(SITE + "/quick");
    await until("choice", () => js(`document.querySelectorAll(".quick button").length === 1 && document.querySelector(".quick .kind").textContent === "WEB"`));
    await press("Enter", "Enter", 13);
    await until("page", async () => (await shown(SITE + "/quick")) === "visible");
    check("Web: quick connect opens an address", true);
    await closeTab();
    await until("no pages", async () => !(await web()).length);
  } finally {
    for (const server of servers) server.closeAllConnections(), server.close();
  }
}
