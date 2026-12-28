// A folder shared by two people, each with a copy of the app of their own. Used by run.mjs.
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";

const PASSWORD = "correct horse battery";
const NEW_PASSWORD = "another staple entirely";

export async function testShared({ check, until, sleep, js, text, press, cdp, button, dialog, screen, shot, openNode, launch, use, mainWindow, out, documentFile }) {
  const folder = path.join(out, "team drive");
  const file = path.join(folder, "team.gangway");
  mkdirSync(folder);
  const benData = path.join(out, "ben");
  mkdirSync(benData);

  const items = () => js(`[...document.querySelectorAll(".menu button")].map((b) => b.textContent).join()`);
  const pick = (item) => js(`[...document.querySelectorAll(".menu button")].find((b) => b.textContent === ${JSON.stringify(item)}).click()`);
  const rightClick = async (id) => {
    const at = await js(`(() => { const e = document.getElementById("node-${id}"); e.scrollIntoView({ block: "nearest" }); const r = e.getBoundingClientRect(); return { x: r.x + 60, y: r.y + r.height / 2 }; })()`);
    // The first click in a window that has just started can get lost on the way to it.
    await until("menu", async () => {
      for (const type of ["mousePressed", "mouseReleased"]) await cdp("Input.dispatchMouseEvent", { type, ...at, button: "right", clickCount: 1 });
      await sleep(100);
      return items();
    });
  };
  const plus = async (item) => {
    await js(`document.querySelector('.toolbar button[aria-label="Add"]').click()`);
    await until("menu", items);
    await pick(item);
    await until("dialog", dialog);
  };
  const fill = async (label, value) => {
    await until("field " + label, () => js(`(() => { const i = [...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim().startsWith(${JSON.stringify(label)}))?.querySelector("input"); i?.focus(); i?.select(); return !!i; })()`));
    await text(value);
  };
  const closed = () => until("dialog to close", async () => (await dialog()) === "", 15000);
  const save = async (label = "Save") => {
    await button(label);
    await closed();
  };
  const row = (id) => js(`document.getElementById("node-${id}")?.innerText.replace(/\\s+/g, " ") ?? ""`);
  const mark = (id) => js(`document.querySelector("#node-${id} .mark")?.textContent ?? ""`);
  const why = (id) => js(`document.querySelector("#node-${id} .mark")?.title ?? ""`);
  const choose = (id) => js(`document.getElementById("node-${id}").click()`);
  const edit = async (id) => {
    await choose(id);
    await press("F2", "F2", 113);
    if (!(await dialog())) await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
    await until("editor", async () => (await dialog()).includes("Edit "));
  };
  const change = async (id, label, value) => {
    await edit(id);
    await fill(label, value);
    await save();
  };
  const host = async (id) => {
    await edit(id);
    const value = await js(`[...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.startsWith("Host name")).querySelector("input").value`);
    await button("Cancel");
    await closed();
    return value;
  };
  const clash = () => js(`document.querySelector(".clash")?.textContent ?? ""`);
  const own = () => readFileSync(documentFile, "utf8");
  const shareName = "keys";

  // Anna is the app that all the other tests use.
  const anna = () => use(mainWindow);
  let ben = await launch(benData, "ben");
  const asBen = () => use(ben.socket);
  try {
    anna();
    await cdp("Emulation.setFocusEmulationEnabled", { enabled: true });
    await rightClick(shareName);
    check("Shared: a folder can be shared with others", (await items()).includes("Share with others"), await items());
    await pick("Share with others");
    await fill("File", `"${file}"`);
    await fill("Password", "too short");
    await fill("Password again", "too short");
    await button("Share");
    await sleep(200);
    const refused = await js(`!document.querySelector("dialog input[type=password]").validity.valid`);
    await fill("Password", PASSWORD);
    await fill("Password again", PASSWORD + "x");
    await button("Share");
    await until("warning", async () => (await dialog()).includes("aren't the same"));
    check("Shared: refuses short and mistyped passwords", refused && !existsSync(file));
    await fill("Password again", PASSWORD);
    await shot("40-share");
    await button("Share");
    await closed();
    check("Shared: the folder stays in the list, and leaves this computer's own file", (await row("anykey")).includes("Any key") && (await mark(shareName)) === "Shared" && !own().includes("Any key") && own().includes("Test SSH"));
    const raw = readFileSync(file, "latin1");
    check("Shared: nothing in the file can be read without the password", !/Any key|127\.0\.0\.1|agent|uptime/.test(raw) && raw.startsWith("{") && readdirSync(folder).join() === "team.gangway");

    asBen();
    await until("empty list", () => js(`document.querySelector(".tree")?.textContent === "No connections yet."`));
    await plus("Open shared folder");
    await fill("File", file);
    await fill("Password", "not the password");
    await button("Open");
    await until("refusal", async () => (await dialog()).includes("That password isn't right."));
    await fill("Password", PASSWORD);
    await button("Open");
    await closed();
    check("Shared: someone else opens it with the password", (await row("anykey")).includes("Any key") && (await row("tunnels")).includes("With tunnels"));
    await openNode("anykey");
    await until("shell", async () => {
      if ((await dialog()).includes("Trust this server?")) await button("Trust and connect");
      return (await screen()).includes("SSH-READY");
    });
    check("Shared: and connects with what the folder sets", true);
    await js(`document.querySelector('.tabs .show-tasks').click()`);
    await until("tasks", items);
    check("Shared: tasks for the folder come along, and others don't", (await items()).includes("Keys only") && !(await items()).includes("Say hello"), await items());
    await press("Escape", "Escape", 27);
    await js(`document.querySelector('.tab[data-active="true"] .close').click()`);

    // Ben has an account of his own on the servers.
    const personal = async (user) => {
      await rightClick(shareName);
      await pick("My sign-in");
      await until("dialog", async () => (await dialog()).includes("Only for you, on this computer."));
      const set = await js(`(() => { const s = document.querySelector("dialog select"); const was = s.value; Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, ${JSON.stringify(user ? "prompt" : "inherit")}); s.dispatchEvent(new Event("change", { bubbles: true })); return was; })()`);
      if (user) await fill("User name", user);
      await shot("44-my-sign-in");
      await save();
      return set;
    };
    const kept = readFileSync(file);
    await personal("user");
    await openNode("anykey");
    await until("password", async () => (await dialog()).includes("Password for user"));
    await text("pass");
    await press("Enter", "Enter", 13);
    await until("shell", async () => (await screen()).includes("SSH-READY"));
    await js(`document.querySelector('.tab[data-active="true"] .close').click()`);
    await edit("anykey");
    const other = await dialog();
    await button("Cancel");
    await closed();
    await sleep(3500);
    check("Shared: one person can sign in with an account of their own", readFileSync(file).equals(kept) && readFileSync(path.join(benData, "personal.json"), "utf8").includes('"user"') && !other.includes("your own sign-in"));

    anna();
    await change("anykey", "Name", "Renamed by Anna");
    asBen();
    const start = Date.now();
    await until("Anna's change", async () => (await row("anykey")).includes("Renamed by Anna"));
    check("Shared: changes show up at the other person's", true, `${Date.now() - start} ms`);

    await edit("dropcast");
    await fill("Host name", "ben.example");
    anna();
    await change("dropcast", "Host name", "anna.example");
    await change("tunnels", "Name", "Also by Anna");
    asBen();
    await until("Anna's second change", async () => (await row("tunnels")).includes("Also by Anna"));
    await button("Save");
    await until("question", async () => (await dialog()).includes("Someone else has just changed this"));
    check("Shared: warns before saving over what someone changed meanwhile", (await dialog()).includes('Address is now "anna.example"'));
    await shot("41-changed-meanwhile");
    await save();
    anna();
    await until("Ben's change", async () => (await js(`document.getElementById("node-dropcast").title`)).includes("ben.example"));
    check("Shared: and saves it when told to", true);

    // Without the drive, both go on.
    const away = path.join(out, "team drive (away)");
    renameSync(folder, away);
    await until("offline", async () => (await mark(shareName)) === "Offline");
    check("Shared: says when the file can't be reached, and keeps the connections", (await why(shareName)).includes("can't be reached") && (await row("anykey")).includes("Renamed"), await why(shareName));
    await change("dropcast", "Host name", "anna.offline");
    asBen();
    await until("offline", async () => (await mark(shareName)) === "Offline");
    await change("dropcast", "Host name", "ben.offline");
    await change("anykey", "Host name", "127.0.0.2");
    // Closed before the drive is back.
    ben.kill();
    await sleep(300);
    renameSync(away, folder);
    anna();
    await until("online", async () => (await mark(shareName)) === "Shared", 15000);

    ben = await launch(benData, "ben");
    await until("locked folder", async () => (await mark(shareName)) === "Locked");
    check("Shared: is locked after a start, and shows nothing", (await js(`document.querySelectorAll(".node").length`)) === 1);
    await choose(shareName);
    await fill("Password", PASSWORD);
    await shot("42-unlock");
    await save("Unlock");
    await until("clash", clash);
    check("Shared: tells who changed the same thing", (await clash()) === "1 change clashes with someone else's", await clash());
    await js(`document.querySelector(".clash").click()`);
    await until("choice", dialog);
    const question = await dialog();
    check("Shared: shows both", /ben\.offline[^]*anna\.offline/.test(question) && question.includes("changed by anna"), question.split("\n").slice(2, 9).join(" / "));
    await shot("43-clash");
    await button("Use mine");
    await closed();
    check("Shared: what didn't clash was kept without asking", (await host("anykey")) === "127.0.0.2");
    anna();
    await until("Ben's changes", async () => (await js(`document.getElementById("node-dropcast").title`)).includes("ben.offline") && (await js(`document.getElementById("node-anykey").title`)).includes("127.0.0.2"));
    check("Shared: work done offline reaches the others", (await clash()) === "");

    // Moving things in and out.
    await edit("rsakey");
    const jumps = await js(`[...document.querySelectorAll("dialog label")].find((l) => l.textContent.startsWith("Jump host"))?.innerText ?? ""`);
    await js(`(() => { const s = [...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent === "Folder").querySelector("select"); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, "keys"); s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
    await until("note", async () => (await dialog()).includes("Everyone who shares that folder"));
    const offered = await js(`[...document.querySelectorAll("dialog label")].find((l) => l.textContent.startsWith("Jump host")).innerText`);
    check("Shared: only offers jump hosts that the others have too", jumps.includes("Bastion") && !offered.includes("Bastion"));
    await save();
    asBen();
    await until("moved connection", async () => (await row("rsakey")).includes("RSA key"));
    check("Shared: a connection moved into the folder reaches the others", !own().includes("RSA key"));

    anna();
    await rightClick(shareName);
    check("Shared: a shared folder can't be deleted by accident", (await items()) === "New connection,New folder,Edit,Sharing,My sign-in", await items());
    await pick("Sharing");
    await until("settings", async () => (await dialog()).includes("Up to date."));
    await button("Change password…");
    await fill("Password", NEW_PASSWORD);
    await fill("Password again", NEW_PASSWORD);
    await save("Change password");
    asBen();
    await until("new password", async () => (await mark(shareName)) === "New password");
    await rightClick(shareName);
    await pick("Enter new password");
    await fill("Password", PASSWORD);
    await button("Unlock");
    await until("refusal", async () => (await dialog()).includes("That password isn't right."));
    await fill("Password", NEW_PASSWORD);
    await save("Unlock");
    await until("shared again", async () => (await mark(shareName)) === "Shared");
    check("Shared: after a new password, the old one no longer opens it", true);

    // As if it had been chosen in the list of 1Password items.
    ben.kill();
    const listFile = path.join(benData, "shared.json");
    const list = JSON.parse(readFileSync(listFile, "utf8"));
    check("Shared: saves where the file is, and never its password", list[0].path === file && !/horse|staple/.test(JSON.stringify(list)));
    list[0].passwordRef = "op://Servers/Team/password";
    writeFileSync(listFile, JSON.stringify(list));
    await sleep(300);
    ben = await launch(benData, "ben");
    await until("locked folder", async () => (await mark(shareName)) === "Locked");
    await choose(shareName);
    await until("open", async () => (await mark(shareName)) === "Shared");
    await closed();
    check("Shared: unlocks with the password in 1Password", (await row("rsakey")).includes("RSA key"));
    check("Shared: remembers one's own sign-in", (await personal("")) === "prompt" && !readFileSync(path.join(benData, "personal.json"), "utf8").includes('"user"'));
    await personal("user");

    await rightClick(shareName);
    await pick("Sharing");
    await button("Remove from this computer…");
    await until("question", async () => (await dialog()).includes("The file stays where it is"));
    await save("Remove");
    await until("empty list", () => js(`document.querySelector(".tree")?.textContent === "No connections yet."`));
    check("Shared: can be removed from one computer only", existsSync(file) && !readdirSync(benData).some((n) => n.endsWith(".copy")) && readFileSync(path.join(benData, "personal.json"), "utf8").trim() === "{}");
    anna();
    check("Shared: and goes on for the others", (await mark(shareName)) === "Shared" && (await row("anykey")).includes("Renamed"));
  } finally {
    ben.kill();
    anna();
    await cdp("Emulation.setFocusEmulationEnabled", { enabled: false });
  }
}
