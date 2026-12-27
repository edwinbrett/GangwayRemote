// Serial consoles, against a named pipe that stands in for a port. Used by run.mjs.
import { readFileSync } from "node:fs";

const PIPE = "\\\\.\\pipe\\gangway-test-console";
const node = (id, name, host, more) => ({ id, parentId: "site", name, kind: "serial", host, port: null, credential: { mode: "inherit", username: "", domain: "", passwordRef: "", privateKey: "" }, notes: "", ...more });

/** In the folder with a jump host, which must not matter. */
export const SERIAL_NODES = [node("console", "Core switch", PIPE), node("noport", "Unplugged", "COM250")];

export async function testSerial({ check, until, js, text, press, button, dialog, screen, notice, shot, openNode, logged, documentFile }) {
  const length = () => logged(0).length;
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const enter = () => press("Enter", "Enter", 13);

  const start = length();
  await openNode("console");
  await until("hint", async () => (await screen()).includes("Press Enter if nothing appears"));
  await enter();
  await until("prompt", async () => (await screen()).includes("switch>"));
  await text("show version");
  await until("echo", async () => (await screen()).includes("switch> show version"));
  check("Serial: opens without a jump host or sign-in, and typing round-trips", (await dialog()) === "" && !/ssh/.test(logged(start)));
  check("Serial: offers Tasks and Break, but no Files", (await js(`[...document.querySelectorAll(".tools button")].map((b) => b.textContent).join()`)).endsWith("Tasks,Break"));
  await js(`document.querySelector(".send-break").click()`);
  await text("F");
  await until("flood", async () => (await screen()).includes("LOG-DONE"), 30000);
  check("Serial: heavy output arrives complete", true);
  await shot("28-serial");

  // One session at a time can have a port.
  await openNode("console");
  await until("refusal", async () => (await notice()).includes("in use by another program"));
  check("Serial: a port that is taken is explained", true, (await notice()).split("\n")[0]);
  await closeTab();

  await js(`document.querySelector(".session:not([hidden]) .xterm-helper-textarea").focus()`);
  let from = length();
  await text("X");
  await until("notice", async () => (await notice()).includes("Reconnecting"));
  const lost = (await notice()).split("\n")[0];
  await until("open again", async () => logged(from).includes("console opened") && (await notice()) === "", 20000);
  await text("back");
  await until("echo", () => logged(from).includes('console got "back"') || /console got "b"/.test(logged(from)));
  check("Serial: reconnects when the port comes back", true, lost);
  from = length();
  await closeTab();
  await until("closed", () => logged(from).includes("console closed"));
  check("Serial: closing the tab frees the port", true);

  await openNode("noport");
  await until("reason", async () => (await notice()).includes("There is no port COM250"));
  check("Serial: a missing port is explained", true, (await notice()).split("\n")[0]);
  await closeTab();

  await js(`document.getElementById("node-noport").click()`);
  await js(`[...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit").click()`);
  await until("editor", async () => (await dialog()).includes("Flow control") && /Found on this computer|No serial ports found/.test(await dialog()));
  check("Serial: the editor asks for port settings only", !/Jump host|Credentials|Host name/.test(await dialog()));
  const fill = (label, value) => js(`(() => { const l = [...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === ${JSON.stringify(label)}); const i = l.querySelector("input,select"); const p = i.tagName === "SELECT" ? HTMLSelectElement : HTMLInputElement; Object.getOwnPropertyDescriptor(p.prototype, "value").set.call(i, ${JSON.stringify(value)}); i.dispatchEvent(new Event(i.tagName === "SELECT" ? "change" : "input", { bubbles: true })); })()`);
  await fill("Speed (baud)", "115200");
  await fill("Parity", "even");
  await fill("Data bits", "7");
  await fill("Flow control", "rtscts");
  await shot("29-serial-editor");
  await button("Save");
  await until("saved", async () => (await dialog()) === "");
  const saved = JSON.parse(readFileSync(documentFile, "utf8")).nodes.find((n) => n.id === "noport").serial;
  check("Serial: the settings are saved", JSON.stringify(saved) === JSON.stringify({ baud: 115200, dataBits: 7, parity: "even", stopBits: 1, flow: "rtscts" }), JSON.stringify(saved));

  await js(`document.querySelector('input[type="search"]').focus()`);
  await text("com251");
  await until("choice", () => js(`document.querySelectorAll(".quick button").length === 1 && document.querySelector(".quick .kind").textContent === "COM"`));
  await enter();
  await until("reason", async () => (await notice()).includes("There is no port com251"));
  check("Serial: quick connect knows a port by its name", true);
  await closeTab();
}
