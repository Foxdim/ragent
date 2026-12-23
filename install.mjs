import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const source = fileURLToPath(new URL(".", import.meta.url));
const root = join(homedir(), ".ragent");
const flags = new Set(process.argv.slice(2));
const windows = process.platform === "win32";
const binary = windows ? "ragent.exe" : "ragent";
const node = process.execPath;
const vsix = join(source, "ragent.vsix");
function run(command, args, cwd = source) {
  const result = spawnSync(command, args, { cwd, stdio: "inherit", shell: windows && command === "npm" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw Error(`${command} ${args[0]} failed (${result.status})`);
}

function packageExtension(dependencies) {
  for (const name of ["typescript", "@vscode/vsce"]) {
    if (!existsSync(join(dependencies, "node_modules", name, "package.json")))
      throw Error(`Missing devDependency "${name}" for extension packaging; run: npm ci --include=dev`);
  }
  const stage = mkdtempSync(join(tmpdir(), "ragent-vsix-"));
  try {
    for (const name of ["package.json", "extension.ts"])
      copyFileSync(join(source, "vscode", name), join(stage, name));
    run(node, [join(dependencies,"node_modules/typescript/bin/tsc"),"--target","es2022","--module","commonjs","--typeRoots",join(dependencies,"node_modules/@types"),"--types","node,vscode","--skipLibCheck","extension.ts"],stage);
    rmSync(join(stage,"extension.ts"));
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
  const [major, minor] = process.versions.node.split(".").map(Number);
  if (major < 22 || (major === 22 && minor < 13) || (major === 23 && minor < 4))
    throw Error("node:sqlite requires Node.js 22.13+ or 23.4+ (Node 24 recommended)");
  for (const flag of flags) {
    if (!["--package-only", "--vscode", "--with-deps"].includes(flag))
      throw Error(`Unknown argument: ${flag}`);
  }
  if (flags.has("--package-only")) return packageExtension(source);
  mkdirSync(join(root, "bin"), { recursive: true, mode: 0o700 });
  mkdirSync(join(root, "runtime"), { recursive: true, mode: 0o700 });
  console.log("[1/4] Rust / Ragent");
  run("cargo", ["build", "--locked", "--release", "--target-dir", join(source, "target")]);
  console.log("[2/4] Playwright / Chromium");
  for (const name of [
    "LICENSE",
    "package.json",
    "package-lock.json",
  ]) {
    copyFileSync(join(source, name), join(root, name));
  }
  for (const name of readdirSync(join(source, "runtime")).filter((f) => f.endsWith(".mjs") && !f.includes(".test.")))
    copyFileSync(join(source, "runtime", name), join(root, "runtime", name));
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
  process.exitCode = 1;
}
