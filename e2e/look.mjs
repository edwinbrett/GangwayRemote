// Open sessions and icons in the list, and the appearance of all windows. Used by run.mjs.
export async function testLook({ check, until, js, cdp, choose, dialog, button, shot, screen, newWindow, openNode, trustIfAsked, use, mainWindow }) {
  const mark = (id) => js(`document.querySelector("#node-${id} .open .dot")?.getAttribute("aria-label") ?? ""`);
  const style = (selector, property) => js(`getComputedStyle(document.querySelector(${JSON.stringify(selector)})).getPropertyValue(${JSON.stringify(property)}).trim()`);
  const pick = (name, value) => js(`document.querySelector('dialog input[name="${name}"][value="${value}"]').click()`);
  const appearance = async () => {
    await js(`document.querySelector('.toolbar button[aria-label="Import, tasks and appearance"]').click()`);
    await until("menu", () => js(`!!document.querySelector(".menu")`));
    await js(`[...document.querySelectorAll(".menu button")].find((b) => b.textContent === "Appearance").click()`);
    await until("dialog", async () => (await dialog()).startsWith("Appearance"));
  };
  const clear = () => js(`document.querySelectorAll(".tab .close").forEach((b) => b.click())`);

  await clear();
  const name = await js(`document.querySelector("#node-anykey .name").textContent`);
  check("List: no marks without sessions", (await js(`document.querySelectorAll(".node .open").length`)) === 0);
  await openNode("anykey");
  await until("shell", async () => (await trustIfAsked(), (await screen()).includes("SSH-READY")));
  await until("mark", async () => (await mark("anykey")) === "Connected");
  check("List: shows which connection is open", (await js(`document.querySelectorAll(".node .open").length`)) === 1 && (await js(`document.getElementById("node-anykey").dataset.connected`)) === "true");
  await openNode("anykey");
  await until("two", async () => (await mark("anykey")) === "2 open sessions");
  check("List: counts several sessions", (await js(`document.querySelector("#node-anykey .open").innerText.trim()`)) === "2");
  await js(`document.querySelector(".tab .close").click()`);
  await until("one", async () => (await mark("anykey")) === "Connected");

  await until("shell again", async () => (await screen()).includes("SSH-READY"));
  await choose(name, "Move to new window");
  const other = await until("new window", () => newWindow());
  await until("its shell", async () => (await screen()).includes("SSH-READY"));
  use(mainWindow);
  await until("empty strip", () => js(`document.querySelectorAll(".tab").length === 0`));
  check("List: also shows sessions in other windows", (await mark("anykey")) === "Connected", await mark("anykey"));

  check("Icons: replace the text, which can still be read out", (await js(`!!document.querySelector("#node-anykey .kind svg")`)) && (await js(`document.querySelector("#node-anykey .kind").textContent`)) === "SSH");
  check("Icons: every kind in the list has one", await js(`[...document.querySelectorAll(".node:not(.folder)")].every((n) => n.querySelector(".kind svg"))`));
  const folder = await js(`(() => { let n = document.getElementById("node-anykey"); while (!n.classList.contains("folder")) n = n.previousElementSibling; n.click(); return n.id.slice(5); })()`);
  await until("folder to close", () => js(`!document.getElementById("node-anykey")`));
  check("List: a closed folder shows that something inside is open", (await mark(folder)) === "Connected inside", await mark(folder));
  await js(`document.getElementById("node-${folder}").click()`);
  await until("folder to open", () => js(`!!document.getElementById("node-anykey")`));
  check("List: an open folder leaves it to what is inside", (await mark(folder)) === "");
  await shot("30-list");

  await appearance();
  await shot("31-appearance");
  await pick("mode", "light");
  await pick("theme", "sand");
  check("Theme: applies right away", (await style("aside", "background-color")) === "rgb(239, 232, 220)", await style("aside", "background-color"));
  await pick("terminal", "match");
  await js(`document.querySelector('dialog input[aria-label="Teal"]').click()`);
  check("Theme: takes another highlight color", (await style("dialog .primary", "background-color")) === "rgb(11, 122, 117)");
  await shot("32-sand");
  use(other);
  await until("the other window to follow", async () => (await style("body", "color-scheme")) === "light" && (await js(`document.documentElement.dataset.theme`)) === "sand");
  const paper = `getComputedStyle(document.querySelector(".xterm .xterm-scrollable-element")).backgroundColor`;
  await until("light terminal", async () => (await js(paper)) === "rgb(250, 246, 239)");
  check("Theme: reaches other windows and open terminals", true);
  await shot("33-light-terminal");
  use(mainWindow);

  await pick("mode", "dark");
  for (const theme of ["neutral", "forest", "contrast"]) {
    await pick("theme", theme);
    await shot(`34-${theme}`);
  }
  check("Theme: high contrast is black and white", (await style("aside", "background-color")) === "rgb(0, 0, 0)" && (await js(`getComputedStyle(document.querySelector("aside")).color`)) === "rgb(255, 255, 255)");
  await pick("kinds", "text");
  check("Icons: can be text instead", (await js(`!document.querySelector("#node-anykey .kind svg")`)) && (await js(`document.querySelector("#node-anykey .kind").textContent`)) === "SSH");
  await button("Done");

  const loaded = await js(`performance.timeOrigin`);
  await cdp("Page.reload");
  await until("the list after a reload", async () => (await js(`performance.timeOrigin`)) !== loaded && (await js(`!!document.getElementById("node-anykey")`)));
  check("Theme: is remembered", (await js(`document.documentElement.dataset.theme`)) === "contrast" && (await js(`!document.querySelector("#node-anykey .kind svg")`)));
  await until("marks after a reload", async () => (await mark("anykey")) === "Connected");
  check("List: knows the other windows after a reload", true);

  await appearance();
  await button("Use the defaults");
  await until("defaults", () => js(`document.documentElement.dataset.theme === "harbor" && !!document.querySelector("#node-anykey .kind svg") && !document.documentElement.style.getPropertyValue("--accent")`));
  check("Theme: the defaults can be restored", (await js(`document.documentElement.style.colorScheme`)) === "");
  await button("Done");

  use(other);
  await js(`document.querySelector(".tab .close").click()`).catch(() => {}); // Its window may be gone before it answers.
  use(mainWindow);
  await until("mark to go", async () => (await mark("anykey")) === "");
  check("List: the mark goes with the last session", true);

  // The connections to open again, shown while there are no tabs.
  const recent = () => js(`[...document.querySelectorAll(".recent li button")].map((b) => b.dataset.node)`);
  const listed = await recent();
  check("Recent: shown without tabs, with the last one first and only once", listed[0] === "anykey" && new Set(listed).size === listed.length && listed.length <= 5, listed.join());
  const before = await js(`performance.timeOrigin`);
  await cdp("Page.reload");
  await until("recent after a reload", async () => (await js(`performance.timeOrigin`)) !== before && (await recent())[0] === "anykey");
  check("Recent: is remembered", (await recent()).join() === listed.join() && (await js(`document.querySelector(".recent time").textContent.length > 0`)));
  await shot("35-recent");
  await js(`document.querySelector(".recent li button").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: 500, clientY: 300 }))`);
  await until("its menu", () => js(`[...document.querySelectorAll(".menu button")].some((b) => b.textContent === "Edit")`));
  check("Recent: has the menu of the connection", await js(`document.getElementById("node-anykey").getAttribute("aria-selected") === "true"`));
  await js(`[...document.querySelectorAll(".menu button")].find((b) => b.textContent === "Connect").click()`);
  await until("shell from the menu", async () => (await trustIfAsked(), (await screen()).includes("SSH-READY")));
  await clear();
  await until("recent again", async () => (await recent())[0] === "anykey");
  await js(`document.querySelector(".recent li button").click()`);
  await until("shell from recent", async () => (await trustIfAsked(), (await screen()).includes("SSH-READY")));
  check("Recent: a click connects, and the list makes way", (await js(`document.querySelectorAll(".tab").length`)) === 1 && (await recent()).length === 0);
  await clear();
  await until("recent once more", async () => (await recent())[0] === "anykey");
  const nodes = await js(`document.querySelectorAll(".node").length`);
  await js(`document.querySelector(".recent header button").click()`);
  await until("recent to go", async () => (await recent()).length === 0);
  check("Recent: can be cleared, which keeps the connections", (await js(`document.querySelectorAll(".node").length`)) === nodes && (await js(`localStorage.getItem("recent")`)) === "[]");
}
