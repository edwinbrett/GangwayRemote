// VNC against an independent server and one with a certificate. Used by run.mjs.
const cred = (username = "") => ({ mode: "prompt", username, domain: "", passwordRef: "", privateKey: "" });
const node = (id, name, port, more) => ({ id, parentId: null, name, kind: "vnc", host: "127.0.0.1", port, credential: cred(), notes: "", ...more });

/** Port 5903 is the independent server over a link that can be cut. */
export const VNC_NODES = [
  node("vnc", "Test VNC", null),
  node("vnctls", "Secure VNC", 5901, { credential: cred("user") }),
  node("vncwatch", "Watched VNC", null, { viewOnly: true }),
  node("dropvnc", "Unsteady VNC", 5903),
];

export async function testVnc({ check, until, sleep, js, text, press, click, cdp, button, dialog, notice, shot, openNode, choose, newWindow, onlyMainWindow, unsteadyLink, withClipboard, quadrants, goodPicture, pixel, near, desktopBox, timeDesktop, mainWindow, use, logged }) {
  const length = () => logged(0).length;
  const closeTab = () => js(`document.querySelector('.tab[data-active="true"] .close').click()`);
  const password = async (value, label = "VNC password") => {
    await until("password prompt", async () => (await dialog()).includes(label));
    await text(value);
    await press("Enter", "Enter", 13);
  };
  const marked = (fx, fy) => until("click marker", async () => near(await pixel(fx, fy), "0,0,0"));

  await openNode("vnc");
  await password("wrong");
  await until("refusal", async () => (await notice()).includes("Reconnect") && !(await notice()).includes("Reconnecting"));
  check("VNC: a wrong password ends it, without trying again by itself", /refused|rejected/.test(await notice()), (await notice()).split("\n")[0]);
  await js(`document.querySelector(".session:not([hidden]) .notice button").click()`);
  let from = length();
  await password("pass");
  await until("picture", goodPicture);
  check("VNC: password sign-in and correct picture, without asking for a user name", true, (await quadrants()).join(" "));
  const box = await desktopBox();
  check("VNC: the whole desktop fits in the pane", box.cw === 1024 && box.ch === 768 && box.w <= box.pw + 1 && box.h <= box.ph + 1, `${box.cw}x${box.ch} shown at ${Math.round(box.w)}x${Math.round(box.h)}`);
  await click(box.x + box.w * 0.75, box.y + box.h * 0.75);
  await marked(0.74, 0.75);
  const hit = logged(from).match(/vnc buttons 1 at (\d+),(\d+)/);
  check("VNC: click lands where expected", Math.abs(hit[1] - 768) <= 2 && Math.abs(hit[2] - 576) <= 2, hit[0]);

  await cdp("Input.dispatchMouseEvent", { type: "mouseWheel", x: box.x + 50, y: box.y + 50, deltaX: 0, deltaY: 100 });
  await until("wheel", () => /vnc buttons 16 at/.test(logged(from)));
  check("VNC: the wheel arrives as button 5", true);
  from = length();
  await press("ArrowLeft", "ArrowLeft", 37);
  await press("é", "Digit2", 50);
  await press("Shift", "ShiftLeft", 16);
  await until("keys", () => ["ff51", "e9", "ffe1"].every((k) => logged(from).includes(`vnc key ${k} true`) && logged(from).includes(`vnc key ${k} false`)));
  check("VNC: keys arrive as what they type", true);
  await cdp("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Alt", code: "AltLeft", windowsVirtualKeyCode: 18 });
  await until("alt", () => logged(from).includes("vnc key ffe9 true"));
  await js(`document.activeElement.blur()`);
  await until("alt to be let go", () => logged(from).includes("vnc key ffe9 false"));
  await cdp("Input.dispatchKeyEvent", { type: "keyUp", key: "Alt", code: "AltLeft", windowsVirtualKeyCode: 18 });
  check("VNC: keys are let go when the focus leaves", true);
  await js(`document.querySelector(".session:not([hidden]) canvas").focus()`);

  const time = await timeDesktop();
  check("VNC: keeps up", time.click < 150 && time.burst < 15000, `click to picture ${time.click} ms, 60 full desktops ${time.burst} ms`);
  await shot("26-vnc");

  await choose("Test VNC", "Move to new window");
  await until("window", () => newWindow());
  await until("canvas", () => js(`!!document.querySelector(".session:not([hidden]) canvas")?.width`));
  await until("picture there", goodPicture);
  await js(`document.querySelector(".session canvas").focus()`);
  from = length();
  await press("x", "KeyX", 88);
  await until("key", () => logged(from).includes("vnc key 78 true"));
  check("VNC: moves to another window while connected, even with nothing changing", !logged(from).includes("vnc signed in"));
  const left = () => (logged(0).match(/vnc client left/g) ?? []).length;
  const before = left();
  await js(`document.querySelector(".tab .close").click()`).catch(() => {});
  use(mainWindow);
  await until("window to close", onlyMainWindow);
  await until("server to hear", () => left() > before);
  check("VNC: closing the tab disconnects", true);

  from = length();
  await openNode("vnctls");
  await until("trust prompt", async () => (await dialog()).includes("Trust this server?"));
  check("VNC: a certificate is checked before the password is asked for or sent", (await dialog()).includes("127.0.0.1:5901") && !logged(from).includes("own auth"));
  await button("Trust and connect");
  await password("nope", "Password for user");
  await until("reason", async () => (await notice()).includes("Wrong again."));
  check("VNC: shows the server's own reason", true, (await notice()).split("\n")[0]);
  await js(`document.querySelector(".session:not([hidden]) .notice button").click()`);
  await password("pass", "Password for user");
  await until("picture", goodPicture);
  check("VNC: encrypted sign-in with a user name is preferred, and the certificate remembered", /own security 19/.test(logged(from)) && /own kind 262/.test(logged(from)));
  await until("cursor", async () => (await desktopBox()).cursor.includes("url("));
  check("VNC: pointer is drawn locally", / 5 6, default$/.test((await desktopBox()).cursor), (await desktopBox()).cursor.slice(-14));
  await js(`document.querySelector(".session:not([hidden]) canvas").focus()`);
  await press("m", "KeyM", 77);
  await until("copied area", async () => near(await pixel(0.75, 0.75), "255,0,0"));
  check("VNC: copied areas", true);
  await press("r", "KeyR", 82);
  await until("new size", async () => { const b = await desktopBox(); return b.cw === 1000 && b.ch === 500 && (await goodPicture()); });
  check("VNC: follows the server to another size", true);

  await withClipboard(async ({ ask, getText, refocus }) => {
    from = length();
    await ask("set " + Buffer.from("né\r\nx").toString("base64"));
    await refocus();
    await until("text to arrive", () => logged(from).includes("vnc own text [110, 233, 10, 120]"));
    check("VNC: text copied here pastes there", true);
    from = length();
    await press("c", "KeyC", 67);
    await until("text to come back", async () => (await getText()) === "café\r\nline two");
    await refocus();
    await sleep(300);
    check("VNC: text copied there pastes here, and isn't offered back", !logged(from).includes("own text"));
    await closeTab();

    from = length();
    await openNode("vncwatch");
    await password("pass");
    await until("picture", goodPicture);
    await ask("set " + Buffer.from("private").toString("base64"));
    await refocus();
    const b = await desktopBox();
    await click(b.x + b.w * 0.75, b.y + b.h * 0.75);
    await press("a", "KeyA", 65);
    await sleep(500);
    check("VNC: view only sends no keys, clicks or clipboard", !/vnc (key|buttons|text)/.test(logged(from)));
    await closeTab();
  });

  const link = await unsteadyLink(5903, 5900);
  await openNode("dropvnc");
  await password("pass");
  await until("picture", goodPicture);
  from = length();
  await link.down();
  await until("notice", async () => (await notice()).includes("Reconnecting"));
  const lost = (await notice()).split("\n")[0];
  await link.up();
  await until("desktop again", async () => logged(from).includes("vnc signed in") && (await notice()) === "" && (await goodPicture()), 20000);
  check("VNC: comes back by itself without asking again", (await dialog()) === "", lost);
  const b = await desktopBox();
  await click(b.x + b.w * 0.75, b.y + b.h * 0.75);
  await marked(0.74, 0.75);
  check("VNC: the mouse works again", true);
  await closeTab();
  await link.down();

  await js(`document.getElementById("node-vncwatch").click()`);
  await until("Edit", () => js(`(() => { const b = [...document.querySelectorAll(".actions button")].find((b) => b.textContent === "Edit"); b?.click(); return !!b; })()`));
  await until("editor", async () => (await dialog()).includes("View only"));
  check("VNC: the editor shows its settings", await js(`[...document.querySelectorAll('dialog label.check')].find((l) => l.textContent.includes("View only")).querySelector("input").checked && document.querySelector('dialog input[type="number"]').placeholder === "5900"`));
  await shot("27-vnc-editor");
  await button("Cancel");
  await until("editor to close", async () => (await dialog()) === "");
}
