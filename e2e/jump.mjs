// Reaching the test servers through others. Used by run.mjs.
const cred = (username, more) => ({ mode: "prompt", username, domain: "", passwordRef: "", privateKey: "", ...more });
const node = (id, name, kind, port, more) => ({ id, parentId: "site", name, kind, host: "127.0.0.1", port, credential: { ...cred(""), mode: "inherit" }, notes: "", ...more });

/** Port 2622 is the SSH server over a link that can be cut. */
export const JUMP_NODES = [
  { id: "site", parentId: null, name: "Site", kind: "folder", credential: cred("user"), jump: "bastion" },
  node("bastion", "Bastion", "ssh", 2622, { credential: cred("agent", { sshAgent: true }) }),
  node("web", "Web", "ssh", 2222),
  node("jumptel", "Switch", "telnet", 2323),
  node("jumprdp", "Office PC", "rdp", 3391),
  node("jumpvnc", "Kiosk", "vnc", 5900),
  node("deep", "Behind web", "telnet", 2323, { jump: "web" }),
  node("banned", "Not allowed", "telnet", 1),
  node("nobody", "Nothing there", "telnet", 9),
];

export async function testJump({ check, until, js, text, press, button, dialog, screen, notice, shot, openNode, goodPicture, desktopBox, unsteadyLink, logged }) {
  const length = () => logged(0).length;
  const forwards = (from) => [...logged(from).matchAll(/ssh forward (\S+)/g)].map((m) => m[1]).join();
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const password = async (who) => {
    await until("password for " + who, async () => (await dialog()).includes(`Sign in: ${who}`) && (await dialog()).includes("Password for user"));
    await text("pass");
    await press("Enter", "Enter", 13);
  };
  const trust = async (words) => {
    await until("trust " + words, async () => (await dialog()).includes("Trust this server?") && (await dialog()).includes(words));
    await button("Trust and connect");
  };
  const link = await unsteadyLink(2622, 2222);

  let from = length();
  await openNode("web");
  await trust("connected to 127.0.0.1:2622.");
  await trust("connected to 127.0.0.1:2222 through 127.0.0.1:2622.");
  await password("Web");
  await until("shell", async () => (await screen()).includes("SSH-READY"));
  check("Jump: SSH through the folder's jump host, each server trusted for itself", forwards(from) === "127.0.0.1:2222" && logged(from).includes("for agent"));
  await text("hello");
  await until("echo", async () => (await screen()).includes("$ hello"));
  await text("F");
  await until("flood", async () => (await screen()).includes("FLOOD-DONE"), 30000);
  check("Jump: heavy output arrives complete", true);
  const left = () => (logged(0).match(/ssh client left/g) ?? []).length;
  const before = left();
  await closeTab();
  await until("both connections to end", () => left() >= before + 2);
  check("Jump: closing the tab also disconnects from the jump host", true);

  await openNode("jumprdp");
  await password("Office PC");
  await trust("through 127.0.0.1:2622.");
  await until("picture", goodPicture);
  await until("desktop to fit", async () => { const b = await desktopBox(); return Math.abs(b.cw - b.pw * (await js("devicePixelRatio"))) < 2 && (await goodPicture()); });
  check("Jump: RDP", true);
  await closeTab();
  from = length();
  await openNode("jumpvnc");
  await until("password for Kiosk", async () => (await dialog()).includes("Sign in: Kiosk") && (await dialog()).includes("VNC password"));
  await text("pass");
  await press("Enter", "Enter", 13);
  await until("picture", goodPicture);
  check("Jump: VNC", forwards(from) === "127.0.0.1:5900");
  await closeTab();

  from = length();
  await openNode("deep");
  await password("Web (jump host)");
  await until("banner", async () => (await screen()).includes("TELNET-READY"));
  check("Jump: through two servers, asking for the one in between by name", forwards(from) === "127.0.0.1:2222,127.0.0.1:2323", forwards(from));
  await closeTab();

  for (const [id, words] of [["banned", `"Bastion" doesn't allow connections to 127.0.0.1:1.`], ["nobody", `"Bastion" couldn't connect to 127.0.0.1:9.`]]) {
    await openNode(id);
    await until(words, async () => (await notice()).includes(words), 20000);
    check(`Jump: says why it failed (${id})`, true, (await notice()).split("\n")[0]);
    await closeTab();
  }

  await openNode("jumptel");
  await until("banner", async () => (await screen()).includes("TELNET-READY"));
  await text("admin");
  await until("echo", async () => (await screen()).includes("login: admin"));
  await link.down();
  await until("notice", async () => (await notice()).includes("Reconnecting"));
  const lost = (await notice()).split("\n")[0];
  await link.up();
  await until("banner again", async () => (await notice()) === "" && ((await screen()).match(/TELNET-READY/g) ?? []).length === 2, 20000);
  check("Jump: reconnects after losing the jump host", (await dialog()) === "", lost);
  await closeTab();
  await link.down();

  const select = `[...document.querySelectorAll("dialog label")].find((l) => l.firstChild.textContent.trim() === "Jump host")?.querySelector("select")`;
  const act = async (id, label) => {
    await js(`document.getElementById("node-${id}").click()`);
    await until(label, () => js(`(() => { const b = [...document.querySelectorAll(".actions button")].find((b) => b.textContent === ${JSON.stringify(label)}); b?.click(); return !!b; })()`));
    await until("dialog", async () => (await dialog()) !== "");
  };
  await act("web", "Edit");
  check("Jump: the editor shows what the folder sets", (await js(`${select}.selectedOptions[0].text`)) === "Same as the folder (Bastion)");
  await shot("23-jump-editor");
  await button("Cancel");
  await until("editor to close", async () => (await dialog()) === "");
  await act("bastion", "Edit");
  await js(`(() => { const s = ${select}; Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, "web"); s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
  await button("Save");
  await until("refusal", async () => (await dialog()).includes("go around in a circle"));
  check("Jump: refuses hosts that need each other", true);
  await button("Cancel");
  await until("editor to close", async () => (await dialog()) === "");
  await act("bastion", "Delete");
  check("Jump: deleting one says what depends on it", (await dialog()).includes("It is the jump host of Site, which will connect directly"));
  await button("Cancel");
  await until("question to close", async () => (await dialog()) === "");
}
