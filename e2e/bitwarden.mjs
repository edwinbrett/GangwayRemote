// Bitwarden credentials, against a stand-in for its CLI. Used by run.mjs.
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

const cred = (more) => ({ mode: "bitwarden", username: "", domain: "", passwordRef: "", privateKey: "", ...more });
const node = (id, name, credential, more) => ({ id, parentId: "vaulted", name, kind: "ssh", host: "127.0.0.1", port: 2222, credential, notes: "", ...more });

export const BITWARDEN_NODES = [
  { id: "vaulted", parentId: null, name: "Vaulted", kind: "folder", credential: cred({ username: "bw://0b1c-login/username#Test box", passwordRef: "bw://0b1c-login/password#Test box" }) },
  node("bwfolder", "From the folder", { ...cred(), mode: "inherit" }),
  node("bwkey", "With a key", cred({ username: "vault", privateKey: "bw://0b1c-key/privateKey#Test key" })),
  node("bwgone", "Deleted item", cred({ username: "user", passwordRef: "bw://0b1c-gone/password#Old box" })),
  node("bwtrash", "Trashed item", cred({ username: "user", passwordRef: "bw://0b1c-trash/password#Binned box" })),
  node("bwagent", "Bitwarden agent", { ...cred({ username: "agent" }), sshAgent: true, agentApp: "bitwarden" }),
  node("bwlost", "Bitwarden agent, lost key", { ...cred({ username: "agent" }), sshAgent: true, agentApp: "bitwarden", agentKey: "SHA256:gone", agentKeyName: "Lost key" }),
];

export async function testBitwarden({ check, until, js, text, press, button, dialog, screen, notice, shot, openNode, serverLog, dir, documentFile }) {
  const file = (name) => path.join(dir, name);
  const calls = () => readFileSync(file("log"), "utf8").trim().split("\n");
  /** With a master password. */
  const unlocks = () => calls().filter((c) => c.includes("--passwordenv")).length;
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const enter = () => press("Enter", "Enter", 13);
  const trustIfAsked = async () => (await dialog()).includes("Trust this server?") && (await button("Trust and connect"));
  const shell = () => until("shell", async () => (await trustIfAsked(), (await screen()).includes("SSH-READY")));
  const picker = () => js(`document.querySelector(".picker")?.innerText ?? ""`);
  const typeMaster = async (password) => {
    await until("master password", () => js(`document.querySelector(".picker input[type=password]")?.focus() === undefined && !!document.querySelector(".picker input[type=password]")`));
    await js(`document.querySelector(".picker input[type=password]").select()`);
    await text(password);
    await enter();
  };
  const fill = (label, value) => js(`(() => { const l = [...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === ${JSON.stringify(label)}); const i = l.querySelector("input,select"); Object.getOwnPropertyDescriptor(Object.getPrototypeOf(i), "value").set.call(i, ${JSON.stringify(value)}); i.dispatchEvent(new Event(i.tagName === "SELECT" ? "change" : "input", { bubbles: true })); })()`);
  const valueOf = (label) => js(`[...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === ${JSON.stringify(label)})?.querySelector("input,select").value`);

  // Choosing an item.
  writeFileSync(file("signed-out"), "");
  await js(`document.querySelector('.toolbar button[aria-label="Add"]').click()`);
  await until("plus menu", () => js(`(() => { const b = [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "New connection"); b?.click(); return !!b; })()`));
  await until("editor", async () => (await dialog()).includes("New connection"));
  await fill("Host name or IP address", "127.0.0.1");
  await fill("Port", "2222");
  await fill("Name", "Via Bitwarden");
  await fill("Credentials", "onepassword");
  await fill("Password reference", "op://Servers/Test box/password");
  await fill("Credentials", "bitwarden");
  check("Bitwarden: a 1Password reference doesn't stay behind", (await valueOf("Password reference")) === "");
  await until("picker", () => button("Choose from Bitwarden\u2026"));
  await until("list button", () => button("List items"));
  await until("advice", async () => (await picker()).includes("bw login"));
  check("Bitwarden: says how to sign in to the CLI", true, (await picker()).split("\n").at(-1));
  rmSync(file("signed-out"));
  await button("List items");
  await typeMaster("wrong");
  await until("refusal", async () => (await picker()).includes("Invalid master password"));
  check("Bitwarden: a wrong master password can be corrected", (await dialog()).includes("New connection") && !(await picker()).includes("punycode"));
  await shot("31-bitwarden-unlock");
  await typeMaster("master");
  await until("items", async () => (await picker()).includes("Test key"));
  check("Bitwarden: lists logins and SSH keys only", !(await picker()).includes("Test note"));
  await shot("32-bitwarden-items");
  await js(`[...document.querySelectorAll(".picker li button")].find((b) => b.textContent.startsWith("Test box")).click()`);
  await until("references", async () => (await valueOf("Password reference")) === "bw://0b1c-login/password#Test box");
  await shot("33-bitwarden-chosen");
  await button("Save");
  await until("saved", async () => (await dialog()) === "");
  const saved = readFileSync(documentFile, "utf8");
  check("Bitwarden: saves references only", saved.includes("bw://0b1c-login/username#Test box") && !/"pass"|"master"|key\d+==/.test(saved));

  // Connecting.
  await openNode(JSON.parse(saved).nodes.find((n) => n.name === "Via Bitwarden").id);
  await shell();
  check("Bitwarden: connects without asking again while unlocked", unlocks() === 2);
  check("Bitwarden: reads an item once for user name and password", calls().filter((c) => c.includes("get item")).length === 1);
  await closeTab();
  await openNode("bwkey");
  await shell();
  check("Bitwarden: signs in with an SSH key item", /signed Vault key for vault ssh-ed25519 ok=true/.test(serverLog()));
  await closeTab();
  await openNode("bwgone");
  await until("reason", async () => (await notice()).includes(`"Old box" isn't in Bitwarden any more`));
  check("Bitwarden: a deleted item is named", (await dialog()) === "", (await notice()).split("\n")[0]);
  await closeTab();

  await openNode("bwtrash");
  await until("reason", async () => (await notice()).includes(`"Binned box" isn't in Bitwarden any more`));
  check("Bitwarden: an item in the trash counts as deleted", true);
  await closeTab();

  // Unlocking in a terminal makes the key here useless.
  writeFileSync(file("session"), "someone else's");
  await openNode("bwfolder");
  await until("question", async () => (await dialog()).includes("Unlock Bitwarden"));
  await text("wrong");
  await enter();
  await until("question again", async () => (await dialog()).includes("Invalid master password"));
  await shot("34-bitwarden-prompt");
  await text("master");
  await enter();
  await shell();
  check("Bitwarden: asks again when its session ended elsewhere, with the folder's credentials", true);
  await closeTab();

  const gear = async () => {
    await js(`document.querySelector('.toolbar button[aria-label="Import, tasks and appearance"]').click()`);
    await until("gear menu", () => js(`!!document.querySelector(".menu button")`));
  };
  await gear();
  await until("lock item", () => js(`(() => { const b = [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "Lock Bitwarden"); b?.click(); return !!b; })()`));
  const before = unlocks();
  await openNode("bwfolder");
  await until("question", async () => (await dialog()).includes("Unlock Bitwarden"));
  await openNode("bwkey");
  await until("pointer to the other tab", async () => (await notice()).includes('in the tab that is opening "From the folder"'));
  check("Bitwarden: a second session says where the question is", (await dialog()) === "", await notice());
  const choose = (name) => until("tab", () => js(`(() => { const t = [...document.querySelectorAll('.tab [role="tab"]')].find((t) => t.textContent === ${JSON.stringify(name)}); t?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0 })); t?.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0 })); t?.click(); return !!t; })()`));
  await choose("From the folder");
  await until("question", async () => (await dialog()).includes("Unlock Bitwarden"));
  await text("master");
  await enter();
  await shell();
  await choose("With a key");
  await shell();
  check("Bitwarden: locks from the gear, and two sessions ask only once", unlocks() === before + 1 && (await dialog()) === "");
  await closeTab();
  await closeTab();

  // Windows Hello or Touch ID, through the desktop app.
  writeFileSync(file("desktop"), "");
  writeFileSync(file("session"), "someone else's");
  await openNode("bwfolder");
  await shell();
  check("Bitwarden: unlocks through the desktop app if it can, without a password", unlocks() === before + 1);
  await closeTab();
  rmSync(file("desktop"));

  // The agent of the desktop app.
  const reads = calls().length;
  await openNode("bwagent");
  await shell();
  check("Bitwarden: its SSH agent signs in without the CLI", calls().length === reads);
  await closeTab();
  await openNode("bwlost");
  await until("reason", async () => (await notice()).includes(`"Lost key" isn't in the Bitwarden SSH agent`));
  check("Bitwarden: problems with its agent name the right app", !(await notice()).includes("1Password"));
  await closeTab();
  check("Bitwarden: the master password is never on a command line", calls().length > 10 && !calls().some((c) => /\b(master|wrong)\b/.test(c)));
}
