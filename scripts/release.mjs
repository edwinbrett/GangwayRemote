// Builds the setup file, with the licenses of the libraries and without the paths of this computer. Compilers put the place of every
// library's source into the app for error messages, and with it the name of whoever built it.
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { writeNotices } from "./notices.mjs";

const root = path.dirname(import.meta.dirname);
const home = os.homedir();
const cargo = process.env.CARGO_HOME ?? path.join(home, ".cargo");
const env = { ...process.env };
env.CARGO_ENCODED_RUSTFLAGS = [`--remap-path-prefix=${cargo}=cargo`, `--remap-path-prefix=${root}=gangway-remote`].join("\x1f");
if (process.platform === "win32") {
  // Some of the C code is compiled by its short name, such as CARGO~1.
  const short = execFileSync("cmd", ["/d", "/c", `for %I in ("${cargo}") do @echo %~sI`], { encoding: "utf8", windowsVerbatimArguments: true }).trim();
  env.CFLAGS = [...new Set([cargo, short])].map((dir) => `/d1trimfile:${dir}\\`).join(" ");
}
// The setup file installs the app's license and those of the libraries next to the app.
const notices = path.join(root, "src-tauri/target/notices");
const resources = Object.fromEntries(writeNotices(notices).map((file) => [`target/notices/${file}`, file]));
resources["../LICENSE.md"] = "LICENSE.md";
const config = path.join(notices, "tauri.json");
writeFileSync(config, JSON.stringify({ bundle: { resources } }));
const { status } = spawnSync(`npx tauri build --config "${config}"`, { cwd: root, env, shell: true, stdio: "inherit" });
if (status) process.exit(status);

const app = path.join(root, "src-tauri/target/release", process.platform === "win32" ? "gangway-remote.exe" : "gangway-remote");
const bytes = readFileSync(app);
const found = ["latin1", "utf16le"].filter((encoding) => bytes.includes(Buffer.from(home, encoding)));
if (found.length) {
  console.error(`The app still contains ${home}. Don't publish it.`);
  process.exit(1);
}
console.log("The app contains no paths from your home folder.");
