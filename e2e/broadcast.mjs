// Typing into several sessions at once, against the test servers. Used by run.mjs.
export async function testBroadcast({ check, until, sleep, js, text, button, dialog, screen, shot, openNode, choose, dragTab, tabBox, click, space, newWindow, onlyMainWindow, unsteadyLink, logged, mainWindow, use }) {
  const screens = () => js(`[...document.querySelectorAll(".session:not([hidden])")].map((s) => [...s.querySelectorAll(".xterm-rows > div")].map((d) => d.textContent).join("\\n"))`);
  const typed = (from) => [...logged(from).matchAll(/ssh typed (".*")/g)].map((m) => m[1]);
  const marked = () => js(`[...document.querySelectorAll('.tab[data-broadcast="true"] [role="tab"]')].map((b) => b.textContent).join()`);
  const strip = () => js(`document.querySelector(".show-broadcast")?.textContent ?? ""`);
  const pressStrip = () => js(`document.querySelector(".show-broadcast").click()`);
  const tick = (name) => js(`[...document.querySelectorAll("dialog li label")].find((l) => l.querySelector(".name").textContent === ${JSON.stringify(name)}).querySelector("input").click()`);
  const ticked = () => js(`[...document.querySelectorAll("dialog li label")].filter((l) => l.querySelector("input").checked).map((l) => l.querySelector(".name").textContent).join()`);
  const show = async (name) => {
    const at = await tabBox(name);
    await click(at.x, at.y);
    await sleep(100); // The keyboard follows a moment later.
  };
  const length = () => logged(0).length;

  await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
  await openNode("anykey");
  await until("shell", async () => {
    if ((await dialog()).includes("Trust this server?")) await button("Trust and connect");
    return (await screen()).includes("SSH-READY");
  });
  check("Broadcast: isn't offered for a single terminal", (await strip()) === "");
  await openNode("rsakey");
  await until("second shell", async () => (await screen()).includes("SSH-READY"));
  await openNode("tel");
  await until("telnet", async () => (await screen()).includes("TELNET-READY"));
  const s = await space();
  await dragTab("RSA key", s.x + s.w - 40, s.y + s.h / 2);
  await show("Any key");

  await pressStrip();
  await until("dialog", async () => (await dialog()).includes("Broadcast input"));
  check("Broadcast: starts with only the sessions on screen", (await ticked()) === "Any key,RSA key", await ticked());
  await tick("Test Telnet");
  await shot("23-broadcast-dialog");
  let from = length();
  await button("Start");
  await until("marks", async () => (await marked()).split(",").length === 3);
  check("Broadcast: marks every session that takes part", (await strip()) === "Stop broadcast (3)", await marked());
  await show("Any key");
  await text("to all");
  await until("typing everywhere", async () => typed(from).length === 2 && logged(from).includes("telnet got [116, 111, 32, 97, 108, 108]"));
  await until("echo", async () => (await screens()).every((t) => t.includes("to all")));
  check("Broadcast: typing reaches them all, also over Telnet and behind a tab", true);
  await shot("24-broadcasting");

  // The server asks each terminal what it is, and each has to answer once.
  from = length();
  await text("Q");
  await until("answers", () => typed(from).length >= 2);
  await sleep(300);
  check("Broadcast: a terminal's own answers aren't copied", typed(from).join() === String.raw`"\u{1b}[?1;2c","\u{1b}[?1;2c"`, typed(from).join());

  from = length();
  await js(`document.querySelector('.tabs[data-focused="true"] .show-tasks').click()`);
  await until("tasks", () => js(`!!document.querySelector(".menu button")`));
  await js(`[...document.querySelectorAll(".menu button")].find((b) => b.textContent === "Say hello").click()`);
  await until("task everywhere", () => typed(from).length >= 2 && logged(from).includes("telnet got [101, 99, 104, 111"));
  await sleep(300);
  check("Broadcast: a task runs once in each", typed(from).length === 2 && logged(from).match(/telnet got \[101, 99, 104, 111/g).length === 1, typed(from).join());

  await choose("Test Telnet", "Leave broadcast");
  await until("one fewer", async () => (await strip()) === "Stop broadcast (2)");
  await show("RSA key");
  from = length();
  await text("two of them");
  await until("typing in both", () => typed(from).length === 2);
  check("Broadcast: works from any of them, and one can leave", !logged(from).includes("telnet got"));
  await show("Test Telnet");
  from = length();
  await text("only here");
  await until("typing in one", () => logged(from).includes("telnet got"));
  await sleep(200);
  check("Broadcast: typing in a session outside it stays there", typed(from).length === 0);

  await choose("Test Telnet", "Join broadcast");
  await until("three again", async () => (await strip()) === "Stop broadcast (3)");
  await pressStrip();
  await until("stopped", async () => (await strip()) === "Broadcast" && (await marked()) === "");
  await show("Any key");
  from = length();
  await text("alone");
  await until("typing in one", () => typed(from).length);
  await sleep(200);
  check("Broadcast: one click stops it", typed(from).length === 1 && !logged(from).includes("telnet got"));

  // A session that drops must not come back halfway through.
  const link = await unsteadyLink(2522, 2222);
  await openNode("dropcast");
  await until("shell", async () => {
    if ((await dialog()).includes("Trust this server?")) await button("Trust and connect");
    return (await js(`document.querySelectorAll(".tab.connected").length`)) === 4;
  });
  await pressStrip();
  await until("dialog", async () => (await dialog()).includes("Broadcast input"));
  await button("Select all");
  await button("Start");
  await until("four", async () => (await strip()) === "Stop broadcast (4)");
  await link.down();
  await until("one gone", async () => (await strip()) === "Stop broadcast (3)");
  await link.up();
  await until("reconnected", async () => (await screens()).some((t) => (t.match(/SSH-READY/g) ?? []).length === 2), 20000);
  check("Broadcast: a session that drops leaves, and doesn't rejoin by itself", (await strip()) === "Stop broadcast (3)" && !(await marked()).includes("Unsteady"), await marked());

  await choose("RSA key", "Move to new window");
  await until("window", () => newWindow());
  await until("contents", async () => (await screen()).includes("SSH-READY"));
  const there = await marked();
  await js(`document.querySelector(".tab .close").click()`).catch(() => {});
  use(mainWindow);
  await until("window to close", onlyMainWindow);
  check("Broadcast: moving a session to another window takes it out", there === "" && (await strip()) === "Stop broadcast (2)", await strip());
  await js(`[...document.querySelectorAll(".tab")].find((t) => t.textContent.includes("Test Telnet")).querySelector(".close").click()`);
  await until("it to end", async () => (await strip()) === "Broadcast");
  check("Broadcast: ends when only one session is left", (await marked()) === "");
  await js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);
  await link.down();
}
