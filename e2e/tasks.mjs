// Saved commands, against the test SSH and Telnet servers. Used by run.mjs.
import { readFileSync } from "node:fs";

export const TASKS = [
  { id: "t1", name: "Say hello", command: "echo hello\necho again\n", scope: null, confirm: false },
  { id: "t2", name: "Keys only", command: "uptime", scope: "keys", confirm: true },
  { id: "t3", name: "Elsewhere", command: "never", scope: "lab", confirm: false },
  { id: "t4", name: "Only here", command: "echo once", scope: "droptask", confirm: false },
];

export async function testTasks({ check, until, sleep, js, cdp, text, button, dialog, screen, notice, shot, openNode, choose, newWindow, onlyMainWindow, unsteadyLink, documentFile, logged, mainWindow, use }) {
  const items = () => js(`[...document.querySelectorAll(".menu button")].map((b) => b.textContent).join()`);
  const pick = (item) => js(`[...document.querySelectorAll(".menu button")].find((b) => b.textContent === ${JSON.stringify(item)}).click()`);
  const showTasks = async () => {
    await js(`document.querySelector('.tabs[data-focused="true"] .show-tasks').click()`);
    await until("tasks", items);
  };
  const typed = (from) => [...logged(from).matchAll(/ssh typed (".*")/g)].map((m) => m[1]);
  const treeTasks = async (id) => {
    const at = await js(`(() => { const e = document.getElementById("node-${id}"); e.scrollIntoView({ block: "nearest" }); const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
    for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, ...at, button: "right", clickCount: 1 });
    await until("menu", async () => (await items()).includes("Connect and run task"));
    await pick("Connect and run task…");
    await until("tasks", async () => (await items()).includes("Say hello"));
  };
  const trustIfAsked = async () => (await dialog()).includes("Trust this server?") && (await button("Trust and connect"));
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const tabs = () => js(`document.querySelectorAll(".tab").length`);
  const saved = () => JSON.parse(readFileSync(documentFile, "utf8"));

  await openNode("anykey");
  await until("shell", async () => (await trustIfAsked(), (await screen()).includes("SSH-READY")));
  await showTasks();
  check("Tasks: a session offers the ones for it, its folder and everything", (await items()) === "Keys only,Say hello,Manage tasks", await items());
  await shot("19-tasks");
  let from = logged(0).length;
  await pick("Say hello");
  await until("commands", () => typed(from).length);
  check("Tasks: commands are typed into the open session", typed(from)[0] === String.raw`"echo hello\recho again"`, typed(from).join());
  await until("focus", () => js(`document.activeElement?.tagName === "TEXTAREA"`));
  await text("P");
  await until("paste mode", async () => (await screen()).includes("PASTE-ON"));
  from = logged(0).length;
  await showTasks();
  await pick("Say hello");
  await until("commands", () => typed(from).length);
  check("Tasks: several lines go as one piece where the shell supports it", typed(from)[0] === String.raw`"\u{1b}[200~echo hello\recho again\u{1b}[201~"`, typed(from)[0]);

  const before = await tabs();
  await treeTasks("anykey");
  await pick("Keys only");
  await until("question", async () => (await dialog()).includes('Run "Keys only" on Any key?') && (await dialog()).includes("uptime"));
  await shot("20-task-question");
  await button("Cancel");
  await until("question to close", async () => (await dialog()) === "");
  check("Tasks: asks first when told to, and cancelling does nothing", (await tabs()) === before);
  from = logged(0).length;
  await treeTasks("anykey");
  await pick("Keys only");
  await until("question", async () => (await dialog()).includes("Keys only"));
  await button("Run");
  await until("command", () => typed(from).length);
  check("Tasks: connects and runs once the shell is up", (await tabs()) === before + 1 && typed(from).join() === '"uptime"' && /ssh pty/.test(logged(from)));

  // In another window, which has no tasks of its own.
  await choose("Any key", "Move to new window");
  await until("window", () => newWindow());
  await until("contents", async () => (await screen()).includes("SSH-READY"));
  await until("connected", () => js(`!!document.querySelector(".tab.connected")`));
  from = logged(0).length;
  await showTasks();
  const there = await items();
  await pick("Say hello");
  await until("commands", () => typed(from).length);
  check("Tasks: work in a window of their own", there === "Keys only,Say hello", there);
  await closeTab().catch(() => {});
  use(mainWindow);
  await until("window to close", onlyMainWindow);

  const link = await unsteadyLink(2422, 2222);
  from = logged(0).length;
  await treeTasks("droptask");
  await pick("Only here");
  await until("command", async () => (await trustIfAsked(), typed(from).length));
  await link.down();
  await until("notice", async () => (await notice()).includes("Reconnecting"));
  await link.up();
  await until("shell again", async () => (await notice()) === "" && ((await screen()).match(/SSH-READY/g) ?? []).length === 2, 20000);
  await sleep(800); // Longer than a new session waits before running one.
  check("Tasks: a reconnect doesn't run it again", typed(from).join() === '"echo once"', typed(from).join());
  await closeTab();
  await link.down();

  await openNode("tel");
  await until("banner", async () => (await screen()).includes("TELNET-READY"));
  from = logged(0).length;
  await showTasks();
  await pick("Say hello");
  await until("telnet commands", () => logged(from).includes("telnet got [101, 99, 104, 111"));
  check("Tasks: work over Telnet", true);
  await closeTab();

  const set = (label, value) => js(`(() => { const l = [...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === ${JSON.stringify(label)}); const i = l.querySelector("input,select,textarea"); Object.getOwnPropertyDescriptor(Object.getPrototypeOf(i), "value").set.call(i, ${JSON.stringify(value)}); i.dispatchEvent(new Event(i.tagName === "SELECT" ? "change" : "input", { bubbles: true })); })()`);
  await js(`document.querySelector('.toolbar button[aria-label="Import, tasks and appearance"]').click()`);
  await until("gear menu", items);
  await pick("Tasks");
  await until("list", async () => (await dialog()).includes("Say hello"));
  await shot("21-task-list");
  await button("New task");
  await until("editor", async () => (await dialog()).includes("Offer it on"));
  await set("Name", "Restart web");
  await set("Commands", "sudo systemctl restart nginx\nsystemctl status nginx");
  await set("Offer it on", "ssh");
  await shot("22-task-editor");
  await button("Save");
  await until("list again", async () => (await dialog()).includes("Restart web") && (await dialog()).includes("Lab / Test SSH"));
  const made = saved().tasks.find((t) => t.name === "Restart web");
  check("Tasks: can be added", made?.scope === "ssh" && made.command.includes("\nsystemctl status") && saved().nodes.length > 5);
  await js(`document.querySelector('button[aria-label="Delete Restart web"]').click()`);
  await until("deletion", async () => !(await dialog()).includes("Restart web"));
  check("Tasks: can be deleted", !saved().tasks.some((t) => t.name === "Restart web") && saved().tasks.length === 4);
  await button("Done");
  await until("list to close", async () => (await dialog()) === "");

  await js(`document.getElementById("node-droptask").click()`);
  await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Delete").click()`);
  await until("question", async () => (await dialog()).includes("Tasks that are only for it go too: Only here."));
  await button("Delete");
  await until("deletion", () => !saved().nodes.some((n) => n.id === "droptask"));
  check("Tasks: go with the connection they are for, after saying so", saved().tasks.map((t) => t.id).join() === "t1,t2,t3");
}
