// Builds the setup file without the paths of this computer in it. Compilers put the place of every
// library's source into the app for error messages, and with it the name of whoever built it.
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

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
const { status } = spawnSync("npx tauri build", { cwd: root, env, shell: true, stdio: "inherit" });
if (status) process.exit(status);

const app = path.join(root, "src-tauri/target/release", process.platform === "win32" ? "gangway-remote.exe" : "gangway-remote");
const bytes = readFileSync(app);
const found = ["latin1", "utf16le"].filter((encoding) => bytes.includes(Buffer.from(home, encoding)));
if (found.length) {
  console.error(`The app still contains ${home}. Don't publish it.`);
  process.exit(1);
}
console.log("The app contains no paths from your home folder.");
