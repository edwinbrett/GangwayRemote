// Ports on this computer that lead through SSH, against the test servers. Used by run.mjs.
import { readFileSync } from "node:fs";
import net from "node:net";
import { networkInterfaces } from "node:os";

const tunnel = (localPort, port) => ({ localPort, host: "127.0.0.1", port });

/** Port 2722 is the SSH server over a link that can be cut. */
export const TUNNEL_NODES = [
  {
    id: "tunnels", parentId: "keys", name: "With tunnels", kind: "ssh", host: "127.0.0.1", port: 2722, notes: "",
    credential: { mode: "inherit", username: "", domain: "", passwordRef: "", privateKey: "" },
    tunnels: [tunnel(12323, 2323), tunnel(12324, 1), tunnel(12325, 2323)],
  },
];

/** Talks to a port, and tells what came back. */
const call = (port) => new Promise((done) => {
  const socket = net.connect(port, "127.0.0.1");
  const it = { socket, got: "", open: true };
  socket.on("connect", () => done(it));
  socket.on("data", (d) => (it.got += d.toString("latin1")));
  socket.on("error", () => {});
  socket.on("close", () => ((it.open = false), done(it)));
});

export async function testTunnels({ check, until, js, text, button, dialog, screen, notice, shot, openNode, choose, newWindow, onlyMainWindow, unsteadyLink, documentFile, mainWindow, use }) {
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const strip = () => js(`document.querySelector('.tabs[data-focused="true"] .show-tunnels')?.textContent ?? ""`);
  const menu = () => js(`document.querySelector(".menu")?.innerText ?? ""`);
  const pressStrip = () => js(`document.querySelector('.tabs[data-focused="true"] .show-tunnels').click()`);
  const trustIfAsked = async () => (await dialog()).includes("Trust this server?") && (await button("Trust and connect"));

  // Something else on this computer has the third port.
  const squatter = net.createServer().listen(12325, "127.0.0.1");
  const link = await unsteadyLink(2722, 2222);
  await openNode("tunnels");
  await until("shell", async () => (await trustIfAsked(), (await screen()).includes("SSH-READY")));
  await until("strip", async () => (await strip()) === "Tunnel problem");
  await pressStrip();
  await until("menu", async () => (await menu()).includes("localhost:12323 → 127.0.0.1:2323"));
  check("Tunnels: one whose port is taken says so and leaves the rest alone", (await menu()).includes("Port 12325 is already in use on this computer") && ((await menu()).match(/already in use/g) ?? []).length === 1);
  await shot("24-tunnels");
  await pressStrip();

  const first = await call(12323);
  const second = await call(12323);
  await until("banner", () => first.got.includes("TELNET-READY") && second.got.includes("TELNET-READY"));
  first.socket.write("through");
  await until("echo", () => first.got.includes("login: through"));
  check("Tunnels: carry several connections at once, both ways", !second.got.includes("through"));
  second.socket.destroy();
  const big = "0123456789abcdef".repeat(65536);
  const before = first.got.length;
  first.socket.write(big);
  await until("a megabyte back", () => first.got.length >= before + big.length, 20000);
  check("Tunnels: a megabyte each way arrives intact", first.got.slice(before) === big);

  const outside = await new Promise((done) => {
    const own = Object.values(networkInterfaces()).flat().find((a) => a.family === "IPv4" && !a.internal)?.address;
    if (!own) return done("no network");
    const socket = net.connect({ port: 12323, host: own, timeout: 3000 });
    socket.on("connect", () => (socket.destroy(), done("reached")));
    socket.on("error", () => done("refused"));
    socket.on("timeout", () => (socket.destroy(), done("refused")));
  });
  check("Tunnels: can't be reached from the network", outside !== "reached", outside);

  const refused = await call(12324);
  await until("refusal", () => !refused.open);
  await pressStrip();
  await until("reason", async () => (await menu()).includes(`"With tunnels" doesn't allow connections to 127.0.0.1:1.`));
  check("Tunnels: a refused connection closes and says why", true);
  await pressStrip();

  await choose("With tunnels", "Move to new window");
  await until("window", () => newWindow());
  await until("strip there", async () => (await strip()) === "Tunnel problem");
  first.socket.write("moved");
  await until("echo", () => first.got.endsWith("moved"));
  check("Tunnels: stay open while the tab changes windows", first.open);
  await choose("With tunnels", "Move to main window");
  use(mainWindow);
  await until("window to close", onlyMainWindow);
  await until("strip back", async () => (await strip()) === "Tunnel problem");

  await new Promise((done) => squatter.close(done));
  await link.down();
  await until("connection to end", () => !first.open);
  await until("strip to go", async () => (await strip()) === "" && (await notice()).includes("Reconnecting"));
  check("Tunnels: close when the connection drops", !(await call(12323)).open);
  await link.up();
  await until("strip again", async () => (await strip()) === "Tunnels", 20000);
  const again = await call(12325);
  await until("banner", () => again.got.includes("TELNET-READY"));
  check("Tunnels: open again after reconnecting", true);
  await closeTab();
  await until("end", () => !again.open);
  await until("port to close", async () => !(await call(12323)).open);
  check("Tunnels: close with the tab", true);
  await link.down();

  await js(`document.getElementById("node-tunnels").click()`);
  await until("edit", () => js(`(() => { const b = [...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit"); b?.click(); return !!b; })()`));
  await until("editor", async () => (await dialog()).includes("Add tunnel"));
  await button("Add tunnel");
  const fill = (label, value) => js(`(() => { const i = [...document.querySelectorAll('dialog input[aria-label=${JSON.stringify(label)}]')].at(-1); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(i, ${JSON.stringify(value)}); i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
  await until("fourth row", () => js(`document.querySelectorAll(".tunnels .row").length === 4`));
  await fill("Port on this computer", "12323");
  await fill("Host, as the server sees it", " db.internal ");
  await fill("Port there", "5432");
  await button("Save");
  await until("refusal", async () => (await dialog()).includes("Two tunnels"));
  check("Tunnels: the same port twice is refused", true, (await dialog()).match(/Two tunnels.*/)?.[0]);
  await fill("Port on this computer", "15432");
  await js(`document.querySelector(".tunnels").scrollIntoView()`);
  await shot("25-tunnel-editor");
  await js(`document.querySelector('button[aria-label="Remove tunnel 2"]').click()`);
  await button("Save");
  await until("saved", async () => (await dialog()) === "");
  const saved = JSON.parse(readFileSync(documentFile, "utf8")).nodes.find((n) => n.id === "tunnels").tunnels;
  check("Tunnels: can be added and removed", JSON.stringify(saved) === JSON.stringify([tunnel(12323, 2323), tunnel(12325, 2323), { localPort: 15432, host: "db.internal", port: 5432 }]), JSON.stringify(saved.at(-1)));
}
