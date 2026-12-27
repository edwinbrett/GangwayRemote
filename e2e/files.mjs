// The file panel, against the test server's SFTP. Used by run.mjs.
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, utimesSync, writeFileSync } from "node:fs";
import path from "node:path";

const MODIFIED = new Date("2024-01-02T03:04:05Z");

/** Fills the server's folder. See testservers/src/sftp.rs for the special names. */
export function prepare(out) {
  const root = path.join(out, "remote");
  const home = path.join(root, "home", "user");
  for (const folder of ["project/sub", "project/empty", "locked", "keep"]) mkdirSync(path.join(home, folder), { recursive: true });
  const write = (name, data) => writeFileSync(path.join(home, name), data);
  write("notes.txt", "some notes\n");
  write(".profile", "# profile\n");
  write("big.bin", randomBytes(24_000_123));
  write("slow.bin", randomBytes(3_000_000));
  write("..=..=evil.txt", "stay inside");
  write("latest@", "home/user/notes.txt");
  write("project/a.txt", "a");
  write("project/none.txt", "");
  write("project/sub/b.bin", randomBytes(300_000));
  write("project/loop@", "home/user");
  write("keep/safe.txt", "must survive");
  utimesSync(path.join(home, "notes.txt"), MODIFIED, MODIFIED);
  const local = path.join(out, "local");
  mkdirSync(path.join(local, "website", "img", "none"), { recursive: true });
  writeFileSync(path.join(local, "website", "index.html"), "<p>hi</p>");
  writeFileSync(path.join(local, "website", "img", "caf\u00e9.bin"), randomBytes(5_000_001));
  writeFileSync(path.join(local, "notes.txt"), "newer");
  const downloads = path.join(out, "downloads");
  mkdirSync(downloads);
  return { root, home, local, downloads };
}

const same = (a, b) => existsSync(a) && existsSync(b) && readFileSync(a).equals(readFileSync(b));
/** Every path below a folder, for comparing. */
const tree = (folder) => readdirSync(folder, { recursive: true }).map((p) => p.replaceAll("\\", "/")).sort().join();

export async function testFiles({ check, until, js, text, press, button, dialog, screen, notice, shot, openNode, choose, newWindow, unsteadyLink, places, mainWindow, use }) {
  const { home, local, downloads } = places;
  const at = `document.querySelector(".session:not([hidden]) .files")`;
  const names = () => js(`[...(${at}?.querySelectorAll(".file") ?? [])].map((f) => f.dataset.name).join()`);
  const folder = () => js(`${at}?.querySelector(".bar input").value`);
  const problem = () => js(`${at}?.querySelector(':scope > .warning')?.textContent ?? ""`);
  const press1 = (label) => js(`${at}.querySelector('button[aria-label="${label}"]').click()`);
  const row = (name) => `[...${at}.querySelectorAll(".file")].find((f) => f.dataset.name === ${JSON.stringify(name)})`;
  const fire = (name, type, more = "") => js(`${row(name)}.dispatchEvent(new MouseEvent("${type}", { bubbles: true, cancelable: true, ${more} }))`);
  const menu = async (name, item) => {
    await fire(name, "contextmenu", "button: 2, clientX: 900, clientY: 200");
    await until("menu " + item, () => js(`(() => { const b = [...document.querySelectorAll(".menu button")].find((b) => b.textContent === ${JSON.stringify(item)}); b?.click(); return !!b; })()`));
  };
  const go = async (to) => {
    await js(`(() => { const i = ${at}.querySelector(".bar input"); i.focus(); i.select(); })()`);
    await text(to);
    await press("Enter", "Enter", 13);
  };
  const transfers = () => js(`[...(${at}?.querySelectorAll(".transfers li") ?? [])].map((l) => l.querySelector(".name").textContent + ":" + l.dataset.state + ":" + l.querySelector(".grow > :last-child").textContent)`);
  const settled = async (count, ms = 20000) => {
    await until("transfers", async () => { const all = await transfers(); return all.length === count && !all.some((t) => /:(queued|running):/.test(t)); }, ms);
    return transfers();
  };
  const clear = () => js(`[...${at}.querySelectorAll(".transfers button")].find((b) => b.textContent === "Clear finished").click()`);
  const signIn = async (id) => {
    await openNode(id);
    await until("password prompt", async () => {
      await button("Trust and connect");
      return (await dialog()).includes("Password for user");
    });
    await text("pass");
    await press("Enter", "Enter", 13);
    await until("shell", async () => (await screen()).includes("SSH-READY"));
  };
  const showFiles = () => js(`document.querySelector('.tabs .show-files').click()`);
  /** What the system sends when files are dropped on the window. */
  const dropFiles = (paths) => js(`(async () => {
    const b = ${at}.getBoundingClientRect(), r = devicePixelRatio;
    await window.__TAURI_INTERNALS__.invoke("plugin:event|emit", { event: "tauri://drag-drop", payload: { paths: ${JSON.stringify(paths)}, position: { x: (b.x + 50) * r, y: (b.y + 150) * r } } });
  })()`);

  await signIn("ssh");
  await showFiles();
  await until("listing", async () => (await names()).includes("notes.txt"));
  check("Files: opens in the home folder, folders first", (await folder()) === "/home/user" && (await names()) === "keep,locked,project,..\\..\\evil.txt,.profile,big.bin,latest,notes.txt,slow.bin", await names());
  await js(`document.querySelector(".session:not([hidden]) textarea").focus()`);
  await text("beside");
  await until("echo", async () => (await screen()).includes("$ beside"));
  check("Files: the terminal works beside it", await js(`(() => { const s = document.querySelector(".session:not([hidden]) .surface").getBoundingClientRect(), f = ${at}.getBoundingClientRect(); return Math.abs(s.right - f.left) < 2 && f.width > 200; })()`));

  await fire("project", "dblclick");
  await until("folder", async () => (await folder()) === "/home/user/project");
  await press1("Up one folder");
  await until("parent", async () => (await folder()) === "/home/user");
  await go("/home/user/locked");
  await until("refusal", async () => (await problem()).includes("permission"));
  check("Files: moves between folders, and explains one it can't open", (await names()).includes("notes.txt"), await problem());
  await go("/home/user");
  await until("no more problem", async () => (await problem()) === "");

  const started = Date.now();
  await fire("big.bin", "dblclick");
  await settled(1);
  const took = Date.now() - started;
  check("Files: downloads a file intact", same(path.join(home, "big.bin"), path.join(downloads, "big.bin")), `24 MB in ${took} ms`);
  await menu("notes.txt", "Download");
  await menu("notes.txt", "Download");
  await menu("..\\..\\evil.txt", "Download");
  await menu("latest", "Download");
  await fire("project", "contextmenu", "button: 2, clientX: 900, clientY: 200");
  await until("menu", () => js(`!!document.querySelector(".menu")`));
  check("Files: the menu opens at the pointer", (await js(`(() => { const r = document.querySelector(".menu").getBoundingClientRect(); return [r.x, r.y].map(Math.round).join(); })()`)) === "900,200");
  await shot("17-files-menu");
  await press("Escape", "Escape", 27);
  await menu("project", "Download");
  const got = await settled(6);
  check("Files: keeps dates, and never replaces a file here", ["notes.txt", "notes (1).txt"].every((n) => same(path.join(home, "notes.txt"), path.join(downloads, n)) && statSync(path.join(downloads, n)).mtimeMs === MODIFIED.getTime()));
  check("Files: a server can't choose where a download goes", existsSync(path.join(downloads, ".._.._evil.txt")) && !existsSync(path.join(downloads, "..", "..", "evil.txt")));
  check("Files: downloads what a link points at", same(path.join(home, "notes.txt"), path.join(downloads, "latest")));
  check("Files: downloads whole folders, without following links in circles", tree(path.join(downloads, "project")) === "a.txt,empty,none.txt,sub,sub/b.bin" && same(path.join(home, "project/sub/b.bin"), path.join(downloads, "project/sub/b.bin")), tree(path.join(downloads, "project")));
  check("Files: every transfer says it is done", got.every((t) => t.includes(":done:")), got.find((t) => !t.includes(":done:")) ?? "");
  await shot("18-files");
  await clear();

  await fire("slow.bin", "dblclick");
  await until("progress", async () => /slow\.bin:running:[1-9][\d.]* [KM]B of 3\.0 MB/.test((await transfers())[0]));
  await js(`document.querySelector(".session:not([hidden]) textarea").focus()`);
  await text(" meanwhile");
  await until("echo", async () => (await screen()).includes("beside meanwhile"), 1500);
  check("Files: typing carries on during a transfer", (await transfers())[0].includes(":running:"));
  await shot("19-transfer");
  await js(`[...${at}.querySelectorAll(".transfers button")].find((b) => b.textContent === "Cancel").click()`);
  const cancelled = await settled(1);
  check("Files: cancelling leaves nothing behind", cancelled[0].includes(":cancelled:") && !readdirSync(downloads).some((n) => n.startsWith("slow")));
  await clear();

  await dropFiles([path.join(local, "website")]);
  await settled(1);
  await until("new folder in the list", async () => (await names()).includes("website"));
  check("Files: dropping a folder uploads all of it", tree(path.join(home, "website")) === tree(path.join(local, "website")) && same(path.join(local, "website/img/caf\u00e9.bin"), path.join(home, "website/img/caf\u00e9.bin")), tree(path.join(home, "website")));
  await dropFiles([path.join(local, "notes.txt")]);
  await until("question", async () => (await dialog()).includes('Replace "notes.txt" on the server?'));
  await button("Cancel");
  await until("dialog to go", async () => (await dialog()) === "");
  const kept = readFileSync(path.join(home, "notes.txt"), "utf8") === "some notes\n";
  await dropFiles([path.join(local, "notes.txt")]);
  await until("question", async () => (await dialog()).includes("Replace"));
  await button("Replace");
  await settled(2);
  check("Files: asks before replacing on the server", kept && readFileSync(path.join(home, "notes.txt"), "utf8") === "newer");
  await clear();

  await press1("New folder");
  await until("dialog", async () => (await dialog()).includes("New folder"));
  await text("project");
  await button("Create");
  await until("refusal", async () => (await dialog()).includes("already exists"));
  await js(`document.querySelector("dialog input").select()`);
  await text("made");
  await button("Create");
  await until("made", async () => (await names()).includes("made"));
  await menu("made", "Rename");
  await until("dialog", async () => (await dialog()).includes('Rename "made"'));
  await js(`document.querySelector("dialog input").select()`);
  await text("keep");
  await button("Rename");
  await until("refusal", async () => (await dialog()).includes("already exists"));
  await js(`document.querySelector("dialog input").select()`);
  await text("renamed");
  await button("Rename");
  await until("renamed", async () => (await names()).includes("renamed") && !(await names()).includes("made"));
  check("Files: makes and renames folders, and never over another", existsSync(path.join(home, "renamed")) && existsSync(path.join(home, "keep/safe.txt")));

  // `project` contains a link to the home folder, which has to survive.
  await fire("project", "click");
  await fire("renamed", "click", "ctrlKey: true");
  await menu("project", "Delete");
  await until("question", async () => (await dialog()).includes("Delete 2 items from the server?"));
  await button("Cancel");
  await until("dialog to go", async () => (await dialog()) === "");
  const untouched = existsSync(path.join(home, "project/a.txt"));
  await menu("project", "Delete");
  await until("question", async () => (await dialog()).includes("Delete 2 items"));
  await button("Delete");
  await until("gone", async () => !(await names()).includes("project"));
  check("Files: deletes after asking, and never through a link", untouched && !existsSync(path.join(home, "project")) && !existsSync(path.join(home, "renamed")) && existsSync(path.join(home, "keep/safe.txt")) && existsSync(path.join(home, "big.bin")));

  await go("/home/user/keep");
  await until("folder", async () => (await names()) === "safe.txt");
  await go("/home/user");
  await until("home", async () => (await names()).includes("slow.bin"));
  await fire("slow.bin", "dblclick");
  await until("progress", async () => (await transfers())[0]?.includes(":running:"));
  await choose("Test SSH", "Move to new window");
  await until("window", () => newWindow());
  await until("panel there", async () => (await names()).includes("slow.bin") && (await transfers()).length === 1);
  await settled(1);
  check("Files: a transfer carries on when its tab moves to another window", same(path.join(home, "slow.bin"), path.join(downloads, "slow.bin")), (await transfers())[0]);
  await js(`document.querySelector(".tab .close").click()`).catch(() => {});
  use(mainWindow);
  await until("window to close", async () => (await (await fetch("http://127.0.0.1:9333/json")).json()).filter((t) => t.type === "page").length === 1);

  const link = await unsteadyLink(2322, 2222);
  await signIn("dropssh");
  await showFiles();
  await until("listing", async () => (await names()).includes("slow.bin"));
  await fire("slow.bin", "dblclick");
  await until("progress", async () => /:running:[1-9]/.test((await transfers())[0] ?? ""));
  await link.down();
  await until("failure", async () => (await transfers())[0].includes(":failed:"));
  await link.up();
  await until("reconnected", async () => (await notice()) === "", 20000);
  await go("/home/user/keep");
  await until("folder after reconnecting", async () => (await names()) === "safe.txt");
  check("Files: a lost connection ends transfers cleanly, and the panel works again after", !readdirSync(downloads).some((n) => n.endsWith(".part")) && !existsSync(path.join(downloads, "slow (1).bin")));
  await js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  await link.down();
}
