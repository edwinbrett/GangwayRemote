// PowerShell, services, Hyper-V and events. Other computers are stand-ins from manage.ps1, and this one is real. Used by run.mjs.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";

const none = { mode: "inherit", username: "", domain: "", passwordRef: "", privateKey: "" };
const op = { mode: "onepassword", username: "op://Servers/Test box/username", domain: "CORP", passwordRef: "op://Servers/Test box/password", privateKey: "" };
const node = (id, name, kind, host, credential, more) => ({ id, parentId: null, name, kind, host, port: null, credential, notes: "", ...more });

export const MANAGE_NODES = [
  node("pslocal", "My PowerShell", "powershell", "localhost", none),
  node("psremote", "Remote PowerShell", "powershell", "srv1", op, { port: 5986 }),
  node("pstrust", "Untrusted", "powershell", "127.0.0.2", { ...none, mode: "prompt", username: "ana" }),
  node("svclocal", "My services", "services", "localhost", none),
  node("svcremote", "Remote services", "services", "srv1", { ...none, mode: "prompt", username: "CORP\\ana" }),
  node("hvremote", "Remote machines", "hyperv", "hv1", none),
  node("evtlocal", "My events", "events", "localhost", none),
  node("evtremote", "Remote events", "events", "srv1", none),
  node("svcjump", "Services behind the bastion", "services", "intranet.test", none, { parentId: "site", port: 8473 }),
  node("hvjump", "Machines behind the bastion", "hyperv", "intranet.test", none, { parentId: "site", port: 8473 }),
  node("psjump", "Shell behind the bastion", "powershell", "intranet.test", none, { parentId: "site", port: 9 }),
];

export async function testManage({ check, until, sleep, js, text, press, button, dialog, screen, notice, shot, openNode, choose, tabNames, newWindow, closeWindow, mainWindow, use, logFile, logged, unsteadyLink, trustIfAsked }) {
  const log = () => (existsSync(logFile) ? readFileSync(logFile, "utf8") : "");
  const enter = () => press("Enter", "Enter", 13);
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const panel = `document.querySelector(".session:not([hidden]) .manage")`;
  const row = (id) => js(`${panel}?.querySelector('tr[data-id="${id}"]')?.innerText.replace(/\\s+/g, " ") ?? ""`);
  const pick = (id) => js(`${panel}.querySelector('tr[data-id="${id}"]').click()`);
  const act = (label) => js(`(() => { const b = [...${panel}.querySelectorAll(".bar button")].find((b) => b.textContent === ${JSON.stringify(label)} && !b.disabled); b?.click(); return !!b; })()`);
  const actions = () => js(`[...${panel}.querySelectorAll(".bar button")].map((b) => b.textContent).join()`);
  const warning = () => js(`${panel}?.querySelector(".warning span")?.innerText ?? ""`);
  const others = () => [...log().matchAll(/other (\d+)/g)].map((m) => Number(m[1]));

  try {
    // A shell on this computer.
    await openNode("pslocal");
    // Whoever runs the tests may have a prompt of their own.
    await until("prompt", async () => (await screen()).trim() !== "", 20000);
    await sleep(1000);
    await text("'one' + 'two' + $PSVersionTable.PSVersion.Major");
    await enter();
    await until("answer", async () => (await screen()).includes("onetwo5"));
    check("PowerShell: opens on this computer without asking, and typing round-trips", (await dialog()) === "");
    check("PowerShell: offers Tasks", (await js(`[...document.querySelectorAll(".tools button")].map((b) => b.textContent).join()`)).includes("Tasks"));
    await shot("39-powershell");
    // Both arrows move the cursor, in terminals and in fields.
    const left = () => press("ArrowLeft", "ArrowLeft", 37);
    const right = () => press("ArrowRight", "ArrowRight", 39);
    const spell = async () => {
      await text("wz");
      await left();
      await text("x");
      await left();
      await right();
      await text("y");
    };
    await text("'");
    await spell();
    await press("End", "End", 35);
    await text("'.ToUpper()");
    await enter();
    await until("arrows", async () => (await screen()).includes("WXYZ"), 8000).catch(() => {});
    check("Arrows: left and right move the cursor in a terminal", (await screen()).includes("WXYZ"));
    const field = async (selector) => {
      await js(`document.querySelector(${JSON.stringify(selector)}).select()`);
      await spell();
      return js("document.activeElement.value");
    };
    const typed = await field('input[placeholder^="Search"]');
    check("Arrows: and in the search box", typed === "wxyz", typed);
    await press("Escape", "Escape", 27);
    await js(`(() => { const i = document.querySelector('input[placeholder^="Search"]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(i, ""); i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    await js(`document.getElementById("node-pslocal").click()`);
    await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
    await until("editor", async () => (await dialog()).includes("Edit connection"));
    const edited = await field("dialog input[required]");
    check("Arrows: and in the editor", edited === "wxyz", edited);
    await button("Cancel");
    await js(`document.querySelector(".session:not([hidden]) .xterm-helper-textarea").focus()`);

    await text("exit");
    await enter();
    await until("end", async () => (await notice()).includes("Session ended."));
    check("PowerShell: leaving the shell ends the session", true);
    await closeTab();

    // One on another.
    await openNode("psremote");
    await until("remote prompt", async () => /\[Process:\d+\].*PS/.test(await screen()), 40000);
    check("PowerShell: signs in to another computer over HTTPS with 1Password", /connect srv1 port=5986 ssl=True user=CORP\\user password=True/.test(log()), log().split("\n")[0]);
    await text("$PID");
    await enter();
    await until("other process", async () => (await screen()).split("\n").some((l) => l.trim() === String(others()[0])));
    check("PowerShell: commands run on the other computer, and nothing about signing in shows", !/pass|SecureString|gangway-/i.test(await screen()));
    await text("exit");
    await enter();
    await until("end", async () => (await notice()).includes("Session ended."));
    check("PowerShell: leaving the other computer doesn't drop into this one", true);
    await closeTab();

    await openNode("pstrust");
    await until("password prompt", async () => (await dialog()).includes("Password for ana"));
    await text("whatever");
    await enter();
    await until("reason", async () => (await notice()).includes("trusted hosts"), 40000);
    check("PowerShell: Windows' own refusal is explained", (await notice()).includes("TrustedHosts -Value '127.0.0.2'"), (await notice()).split("\n")[0].slice(0, 90));
    await closeTab();

    // Services of this computer, for real. Nothing here is changed.
    await openNode("svclocal");
    await until("services", async () => (await row("EventLog")).includes("Running"), 30000);
    check("Services: lists this computer's own", true, await row("EventLog"));
    await js(`(() => { const i = ${panel}.querySelector("input"); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(i, "eventlog"); i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
    await until("filter", () => js(`${panel}.querySelectorAll("tbody tr").length < 4`));
    check("Services: the filter finds one by its short name", (await row("EventLog")) !== "");
    await closeTab();

    // Those of another.
    await openNode("svcremote");
    await until("password prompt", async () => (await dialog()).includes("Password for CORP\\ana"));
    await text("wrong");
    await enter();
    await until("reason", async () => (await notice()).includes("didn't accept the user name or password"), 30000);
    await js(`[...document.querySelectorAll(".session:not([hidden]) .notice button")].find((b) => b.textContent === "Reconnect").click()`);
    await until("password prompt", async () => (await dialog()).includes("Password for CORP\\ana"));
    await text("pass");
    await enter();
    await until("services", async () => (await row("spool")).includes("Automatic, delayed"), 30000);
    check("Services: a wrong password can be corrected", true, await row("spool"));
    await pick("old");
    await until("choice", () => js(`!!${panel}.querySelector(".bar select")`));
    check("Services: a disabled one can't be started", (await actions()) === "");
    await pick("spool");
    await until("restart", () => act("Restart"));
    await until("question", async () => (await dialog()).includes(`Restart "Print queue"?`));
    check("Services: says what else restarts first", (await dialog()).includes("Fax"));
    await shot("40-services");
    const before = log().length;
    await button("Restart");
    await until("restarted", async () => /stop spool\nstart spool\nstart fax/.test(log().slice(before)));
    await until("running", async () => (await row("spool")).includes("Running") && (await row("fax")).includes("Running"));
    check("Services: restarts one and those that need it", true);
    await until("stop", () => act("Stop"));
    await until("question", async () => (await dialog()).includes(`Stop "Print queue"?`));
    await button("Cancel");
    check("Services: cancelling stops nothing", !/stop spool[^]*stop spool/.test(log().slice(before)));
    await pick("spool");
    await until("stop", () => act("Stop"));
    await until("question", async () => (await dialog()).includes(`Stop "Print queue"?`));
    await button("Stop");
    await until("stopped", async () => (await row("spool")).includes("Stopped") && (await row("fax")).includes("Stopped"));
    await until("start", () => act("Start"));
    await until("running", async () => (await row("spool")).includes("Running"));
    check("Services: stops and starts", true);

    // The connection drops, and is made again by itself.
    const connects = () => log().split("connect srv1").length;
    const made = connects();
    writeFileSync(logFile + ".cut", "");
    await pick("spool");
    await act("Stop");
    await until("made again", async () => connects() > made && (await notice()) === "" && (await row("spool")).includes("Running"), 30000);
    check("Services: reconnects without asking for the password again", (await dialog()) === "", await warning());
    await closeTab();

    // Virtual machines.
    const [web, db] = ["11111111-1111-1111-1111-111111111111", "22222222-2222-2222-2222-222222222222"];
    await openNode("hvremote");
    await until("machines", async () => (await row(web)).includes("Running") && (await row(db)).includes("Off"), 30000);
    check("Hyper-V: lists machines, with your own account", /connect hv1 port= ssl=False user= /.test(log()) && (await row(web)).includes("4 GB 3 d 4 h") && (await row(web)).includes("10.0.0.21"), await row(web));
    await pick(db);
    await until("start", () => act("Start"));
    await until("running", async () => (await row(db)).includes("Running"));
    check("Hyper-V: starts a machine", log().includes("start db01"));
    await pick(web);
    await until("actions", async () => (await actions()).includes("Shut down"));
    await shot("41-hyperv");
    await act("Checkpoint");
    await until("problem", async () => (await warning()).includes("not enough space"));
    check("Hyper-V: a failure is shown, and nothing else changes", (await row(web)).includes("Running"), await warning());
    await act("Shut down");
    await until("question", async () => (await dialog()).includes(`Shut down "web01"?`));
    await button("Shut down");
    await until("off", async () => (await row(web)).includes("Off"), 20000);
    check("Hyper-V: shuts a machine down after asking", log().includes("stop web01 off=False"));

    // To another window.
    const opened = log().split("connect hv1").length;
    await choose("Remote machines", "Move to new window");
    await until("window", () => newWindow());
    await until("list there", async () => (await row(db)).includes("Running"));
    check("Hyper-V: moves to another window without connecting again", log().split("connect hv1").length === opened);
    await closeWindow("Remote machines");
    use(mainWindow);
    await until("back", async () => (await tabNames()).join().includes("Remote machines") && (await row(db)).includes("Running"));
    await closeTab();

    // Events of this computer, for real.
    const set = (label, value) => js(`(() => { const e = ${panel}.querySelector('[aria-label="${label}"]'); Object.getOwnPropertyDescriptor(Object.getPrototypeOf(e), "value").set.call(e, ${JSON.stringify(value)}); e.dispatchEvent(new Event(e.tagName === "SELECT" ? "change" : "input", { bubbles: true })); })()`);
    const count = () => js(`${panel}?.querySelectorAll("tbody tr").length ?? 0`);
    const reading = () => js(`${panel}.querySelector(".bar button").textContent === "Reading…"`);
    await openNode("evtlocal");
    await until("events", async () => (await count()) > 50, 30000);
    await until("logs", () => js(`${panel}.querySelectorAll('[aria-label="Log"] option').length > 4`), 20000);
    check("Events: reads this computer's own logs", true, `${await count()} events`);
    await set("Log", "Security");
    await until("security", async () => !(await reading()) && ((await count()) > 0 || (await warning()) !== ""), 20000);
    check("Events: a log that may not be read says so, rather than being empty", (await count()) > 0 || (await warning()).includes("Event Log Readers"), await warning());
    await closeTab();

    // Those of another.
    await openNode("evtremote");
    await until("events", async () => (await count()) === 500, 30000);
    await js(`${panel}.querySelector("tbody tr").click()`);
    const detail = () => js(`${panel}.querySelector(".detail")?.innerText ?? ""`);
    await until("detail", async () => (await detail()).includes("Second line"));
    check("Events: shows the whole text of one, as text", (await detail()).includes("Record 500 <b>says</b> ü") && (await detail()).includes('Disk "tools"'));
    await shot("43-events");
    await set("Level", "errors");
    await until("errors", async () => (await count()) === 250);
    check("Events: shows only errors", log().includes("events System level=1+2 max=500"));
    await set("Level", "");
    await until("all", async () => (await count()) === 500);
    await js(`[...${panel}.querySelectorAll("button")].find((b) => b.textContent === "Show more").click()`);
    await until("more", async () => (await count()) === 1000);
    check("Events: shows more", log().includes("max=1000"));
    await set("Filter events", "record 77 ");
    await until("filter", async () => (await count()) > 0 && (await count()) < 40);
    check("Events: the filter looks through the text", true);
    await closeTab();

    // Through a jump host, to a page that stands in for Windows' remote management.
    const inside = http.createServer((_, response) => response.setHeader("connection", "close").end("inside"));
    await new Promise((done) => inside.listen(8473, "127.0.0.1", done));
    const link = await unsteadyLink(2622, 2222);
    const signIn = async (name) => {
      await until("password", async () => (await trustIfAsked(), (await dialog()).includes("Sign in: " + name) && (await dialog()).includes("Password for user")));
      await text("pass");
      await enter();
    };
    try {
      let from = logged(0).length;
      await openNode("svcjump");
      await signIn("Services behind the bastion");
      await until("services", async () => (await trustIfAsked(), (await row("spool")).includes("Print queue")), 20000);
      const line = log().split("\n").filter((l) => l.startsWith("connect localhost")).at(-1);
      check("Services: go through the folder's jump host, and sign in at the far end", logged(from).includes("ssh forward intranet.test:8473") && log().includes("reached inside name=False") && /port=\d+ ssl=False user=user password=True/.test(line), line);
      const connects = () => (log().match(/^connect localhost/gm) ?? []).length;
      const once = connects();
      await link.down();
      await until("notice", async () => (await notice()).includes("Reconnecting"));
      const lost = (await notice()).split("\n")[0];
      await link.up();
      await until("services again", async () => (await notice()) === "" && connects() > once && (await row("spool")).includes("Print queue"), 25000);
      check("Services: connect again after losing the jump host", (await dialog()) === "", lost);
      await closeTab();

      await openNode("hvjump");
      await signIn("Machines behind the bastion");
      const web01 = "11111111-1111-1111-1111-111111111111";
      await until("machines", async () => (await row(web01)).includes("web01"), 20000);
      await pick(web01);
      await until("console", () => act("Console"));
      await until("reason", async () => (await warning()).includes("can't go through a jump host"));
      check("Hyper-V: says that Windows' own viewer can't go through a jump host", true, await warning());
      await closeTab();

      await openNode("psjump");
      await signIn("Shell behind the bastion");
      await until("reason", async () => (await notice()).includes(`"Bastion" couldn't connect to intranet.test:9.`), 20000);
      check("PowerShell: says why the jump host can't reach a computer", true);
      await closeTab();
    } finally {
      await link.down();
      inside.closeAllConnections();
      inside.close();
    }

    await js(`document.getElementById("node-svcremote").click()`);
    await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
    await until("editor", async () => (await dialog()).includes("Windows Remote Management"));
    check("Services: the editor asks for a domain and a jump host, and no SSH key", (await dialog()).includes("Domain") && (await dialog()).includes("Jump host") && !/SSH key|clipboard/.test(await dialog()));
    await shot("42-manage-editor");
    await button("Cancel");
    await sleep(100);
  } finally {
    for (const id of others()) {
      try {
        process.kill(id);
      } catch {}
    }
  }
}
