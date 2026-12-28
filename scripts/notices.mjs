// Collects the license texts of everything that ends up in the released app, for the setup file to install.
import { execSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";

const root = path.dirname(import.meta.dirname);
const tauri = path.join(root, "src-tauri");
const kept = path.join(root, "scripts/notices");

// Packages published without their license text. The texts kept here come from their projects.
const KEPT = {
  "clipboard-win": "boost-1.0.txt",
  pageant: "apache-2.0.txt",
  russh: "apache-2.0.txt",
  "russh-cryptovec": "apache-2.0.txt",
  "russh-util": "apache-2.0.txt",
  "webview2-com": "webview2-rs.txt",
  "webview2-com-sys": "webview2-rs.txt",
  "@xterm/addon-serialize": "xterm.txt",
};

const run = (command) => execSync(command, { cwd: tauri, encoding: "utf8", maxBuffer: 1 << 30, stdio: ["ignore", "pipe", "inherit"] });
const isLicense = (file) => /^(licen[cs]e|copying|notice|copyright|unlicense)/i.test(path.basename(file)) && !/\.(spdx|rs|c|h|py|go|js|ts)$/i.test(file);
const read = (file) => readFileSync(file, "utf8").replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n").replace(/[ \t]+$/gm, "").replace(/^\n+|\s+$/g, "");
const licensesIn = (dir, recursive) =>
  readdirSync(dir, { recursive }).filter((file) => !file.includes("node_modules") && isLicense(file) && statSync(path.join(dir, file)).isFile()).sort().map((file) => read(path.join(dir, file)));
const project = (url) => (url ?? "").toLowerCase().replace(/\.git$|\/tree\/.*$|\/$/g, "");

function crates() {
  const target = /^host: (\S+)/m.exec(run("rustc -vV"))[1];
  const shipped = new Set(
    run(`cargo tree --locked -e normal,no-proc-macro --target ${target} --prefix none --format {p}`)
      .split(/\r?\n/).map((line) => /^(\S+) v(\S+)/.exec(line)).filter(Boolean).map(([, name, version]) => `${name} ${version}`),
  );
  const all = JSON.parse(run("cargo metadata --locked --format-version 1")).packages.filter((p) => p.source);
  const dir = (p) => path.dirname(p.manifest_path);
  return all.filter((p) => shipped.has(`${p.name} ${p.version}`)).map((p) => {
    let texts = licensesIn(dir(p), true);
    if (!licensesIn(dir(p), false).length && !KEPT[p.name]) {
      // Packages of one project share its license.
      const sibling = p.repository && all.find((q) => project(q.repository) === project(p.repository) && licensesIn(dir(q), false).length);
      if (sibling) texts = [...texts, ...licensesIn(dir(sibling), false)];
    }
    return { name: p.name, version: p.version, license: p.license, source: `https://crates.io/crates/${p.name}/${p.version}`, texts };
  });
}

function scripts() {
  const found = new Map();
  const visit = (name) => {
    if (found.has(name)) return;
    const dir = path.join(root, "node_modules", name);
    const p = JSON.parse(readFileSync(path.join(dir, "package.json"), "utf8"));
    found.set(name, { name, version: p.version, license: p.license, source: `https://www.npmjs.com/package/${name}/v/${p.version}`, texts: licensesIn(dir, false) });
    Object.keys(p.dependencies ?? {}).forEach(visit);
  };
  Object.keys(JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")).dependencies).forEach(visit);
  return [...found.values()];
}

/** Writes the notices to `out` and returns the names of the files, or throws if a package has no license text. */
export function writeNotices(out) {
  const packages = [...crates(), ...scripts()];
  for (const p of packages) if (!p.texts.length && KEPT[p.name]) p.texts = [read(path.join(kept, KEPT[p.name]))];
  const missing = packages.filter((p) => !p.texts.length);
  if (missing.length) throw new Error(`No license text for ${missing.map((p) => `${p.name} (${p.license})`).join(", ")}. Add it to scripts/notices.`);
  if (process.platform === "win32") {
    packages.push({ name: "Microsoft WebView2 loader", version: "", license: "BSD-3-Clause", source: "https://www.nuget.org/packages/Microsoft.Web.WebView2", texts: [read(path.join(kept, "webview2-loader.txt"))] });
  }
  packages.sort((a, b) => a.name.localeCompare(b.name, "en"));

  // The same text is printed once, under everything it applies to.
  const groups = new Map();
  for (const p of packages) {
    for (const text of new Set(p.texts)) {
      const key = text.replace(/\s+/g, " ");
      if (!groups.has(key)) groups.set(key, { text, names: new Set() });
      groups.get(key).names.add(`${p.name} ${p.version}`.trim());
    }
  }
  const line = "=".repeat(80);
  const notices = [
    "Gangway Remote uses the software below, each part under its own license.",
    "The source of each part is at the address next to it.",
    "The Rust standard library is covered in RUST-NOTICES.html.",
    "",
    ...packages.map((p) => `${`${p.name} ${p.version}`.trim()} - ${p.license} - ${p.source}`),
    ...[...groups.values()].flatMap(({ text, names }) => ["", line, [...names].join(", "), line, "", text]),
    "",
  ].join("\n");

  const rust = path.join(run("rustc --print sysroot").trim(), "share/doc/rust/COPYRIGHT-library.html");
  if (!existsSync(rust)) throw new Error(`The Rust notices are missing: ${rust}`);
  mkdirSync(out, { recursive: true });
  writeFileSync(path.join(out, "THIRD-PARTY-NOTICES.txt"), notices.replace(/\n/g, "\r\n"));
  copyFileSync(rust, path.join(out, "RUST-NOTICES.html"));
  console.log(`Notices for ${packages.length} libraries, ${groups.size} different texts.`);
  return ["THIRD-PARTY-NOTICES.txt", "RUST-NOTICES.html"];
}
