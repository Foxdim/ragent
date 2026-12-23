import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const source = fileURLToPath(new URL(".", import.meta.url));
const root = join(homedir(), ".ragent");
const flags = new Set(process.argv.slice(2));
const windows = process.platform === "win32";
const binary = windows ? "fox.exe" : "fox";
const node = process.execPath;
const vsix = join(source, "ragent.vsix");
function run(command, args, cwd = source) {
  const result = spawnSync(command, args, { cwd, stdio: "inherit", shell: windows && command === "npm" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw Error(`${command} ${args[0]} failed (${result.status})`);
}

function packageExtension(dependencies) {
  const stage = mkdtempSync(join(tmpdir(), "ragent-vsix-"));
  try {
    for (const name of ["package.json", "extension.js"])
      copyFileSync(join(source, "vscode", name), join(stage, name));
    copyFileSync(join(source, "LICENSE"), join(stage, "LICENSE"));
    run(
      node,
      [join(dependencies, "node_modules/@vscode/vsce/vsce"), "package", "--no-dependencies", "--out", vsix],
      stage,
    );
  } finally {
    rmSync(stage, { recursive: true });
  }
  return vsix;
}

function install() {
  if (Number(process.versions.node.split(".")[0]) < 22) throw Error("Node.js 22+ required");
  for (const flag of flags) {
    if (!["--package-only", "--vscode", "--with-deps"].includes(flag))
      throw Error(`Unknown argument: ${flag}`);
  }
  if (flags.has("--package-only")) return packageExtension(source);
  mkdirSync(join(root, "bin"), { recursive: true, mode: 0o700 });
  mkdirSync(join(root, "runtime"), { recursive: true, mode: 0o700 });
  console.log("[1/4] Rust / Fox");
  run("cargo", ["build", "--locked", "--release", "--target-dir", join(source, "target")]);
  console.log("[2/4] Playwright / Chromium");
  for (const name of [
    "LICENSE",
    "package.json",
    "package-lock.json",
    "runtime/index.mjs",
    "runtime/browser.mjs",
  ]) {
    copyFileSync(join(source, name), join(root, name));
  }
  run("npm", ["ci", "--no-fund", "--no-audit", flags.has("--vscode") ? "--include=dev" : "--omit=dev"], root);
  const browserArgs = ["install", "chromium", "--only-shell"];
  if (flags.has("--with-deps")) browserArgs.push("--with-deps");
  run(node, [join(root, "node_modules/playwright/cli.js"), ...browserArgs], root);
  run(
    node,
    [
      "--input-type=module",
      "-e",
      "import {chromium} from 'playwright'; const b=await chromium.launch(); await b.close();",
    ],
    root,
  );
  console.log("[3/4] Bekko Embedding A8M / CPU");
  run(node, [join(root, "runtime/index.mjs"), "setup"], root);
  console.log("[4/4] Ragent");
  const config = join(root, "config.toml");
  if (!existsSync(config)) copyFileSync(join(source, "config.toml"), config);
  writeFileSync(join(root, "node-path"), node, { mode: 0o600 });
  const dest = join(root, "bin", binary);
  copyFileSync(join(source, "target/release", binary), dest);
  run(dest, ["--version"], root);
  if (flags.has("--vscode")) console.log(`VS Code: code --install-extension "${packageExtension(root)}"`);
  console.log(`Start: "${dest}"\nGUI: http://127.0.0.1:4321\nConfig: ${config}`);
}

try {
  install();
} catch (error) {
  console.error(`Installation failed: ${error.message}`);
  console.error("Check your C/C++ build tools, Rust stable and browser libraries (Linux: --with-deps).");
  process.exitCode = 1;
}
