const vscode = require("vscode");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawn } = require("node:child_process");
const { setTimeout: delay } = require("node:timers/promises");

const children = new Set();
const home = path.join(os.homedir(), ".ragent");
const config = path.join(home, "config.toml");

function start(cwd, args, output) {
  const binary =
    vscode.workspace.getConfiguration("ragent").get("binary") ||
    path.join(home, "bin", process.platform === "win32" ? "fox.exe" : "fox");
  if (!path.isAbsolute(binary) || !fs.existsSync(binary) || !fs.existsSync(config)) {
    throw Error("Fox kurulumu bulunamadı. Önce install.sh veya install.ps1 çalıştırın.");
  }
  const child = spawn(binary, ["--config", config, ...args], {
    cwd,
    windowsHide: true,
    shell: false,
    env: { ...process.env, FOX_CWD: cwd },
    stdio: ["ignore", "pipe", "pipe"],
  });
  children.add(child);
  for (const pipe of [child.stdout, child.stderr]) {
    pipe.setEncoding("utf8");
    pipe.on("data", (data) => output.append(data));
  }
  child.once("error", (err) => output.appendLine(err.message));
  child.once("close", () => children.delete(child));
  return child;
}

function canonical(folder) {
  const real = fs.realpathSync.native(folder);
  return process.platform === "win32" ? real.replace(/^\\\\\?\\/, "").toLowerCase() : real;
}

async function open(cwd, output, external) {
  const port = vscode.workspace.getConfiguration("ragent").get("port", 4321);
  const base = `http://127.0.0.1:${port}`;
  async function ready() {
    let response;
    try {
      response = await fetch(base + "/api/status", { signal: AbortSignal.timeout(1500), redirect: "error" });
    } catch (error) {
      if (error.cause?.code === "ECONNREFUSED") return false;
      throw Error("Yerel bağlantı doğrulanamadı. ragent.port ayarını kontrol edin.");
    }
    const status = await response.json().catch(() => null);
    if (!response.ok || status?.app !== "ragent" || !status.workspacePath)
      throw Error(`${port} portunu başka bir uygulama kullanıyor.`);
    if (canonical(status.workspacePath) !== canonical(cwd))
      throw Error(
        `Fox başka bir projede çalışıyor. ragent.port ayarını değiştirin veya diğer Fox oturumunu kapatın.`,
      );
    return true;
  }
  if (!(await ready())) {
    const child = start(cwd, ["--port", String(port)], output);
    try {
      const end = Date.now() + 10000;
      while (!(await ready())) {
        if (!children.has(child) || Date.now() >= end)
          throw Error("Fox başlatılamadı. Ragent çıktı kanalını kontrol edin.");
        await delay(150);
      }
    } catch (error) {
      if (children.has(child)) child.kill();
      throw error;
    }
  }
  const uri = await vscode.env.asExternalUri(vscode.Uri.parse(base));
  if (external) await vscode.env.openExternal(uri);
  else await vscode.commands.executeCommand("simpleBrowser.show", uri.toString());
}

function activate(context) {
  const output = vscode.window.createOutputChannel("Ragent");
  context.subscriptions.push(output);
  for (const action of ["open", "external", "index", "search"]) {
    context.subscriptions.push(
      vscode.commands.registerCommand(`ragent.${action}`, async () => {
        try {
          const root = vscode.workspace.workspaceFolders;
          if (!vscode.workspace.isTrusted || !root?.length) throw Error("Güvenilen bir proje klasörü açın.");
          const editor = vscode.window.activeTextEditor;
          const current = editor && vscode.workspace.getWorkspaceFolder(editor.document.uri);
          const folder =
            current || (root.length === 1 ? root[0] : await vscode.window.showWorkspaceFolderPick());
          if (!folder) return;
          if (!["file", "vscode-remote"].includes(folder.uri.scheme))
            throw Error("Yerel dosya sistemi gerekli.");
          const cwd = folder.uri.fsPath;
          if (action === "open" || action === "external")
            return await open(cwd, output, action === "external");
          let prompt = "/index";
          if (action === "search") {
            const value =
              current && !editor.selection.isEmpty
                ? editor.document.getText(editor.selection).slice(0, 500)
                : "";
            const query = await vscode.window.showInputBox({ title: "Bekko ile kodda ara", value });
            if (!query?.trim()) return;
            prompt = "/search " + query.trim();
          }
          output.show(true);
          await vscode.window.withProgress(
            { location: vscode.ProgressLocation.Notification, title: "Ragent: Bekko", cancellable: true },
            (_, token) =>
              new Promise((resolve, reject) => {
                const proc = start(cwd, [prompt], output);
                const cancel = token.onCancellationRequested(() => proc.kill());
                proc.once("error", reject);
                proc.once("close", (code) => {
                  cancel.dispose();
                  if (code === 0 || token.isCancellationRequested) resolve();
                  else reject(Error("İşlem tamamlanamadı. Ragent çıktı kanalını kontrol edin."));
                });
              }),
          );
        } catch (error) {
          vscode.window.showErrorMessage(error.message);
        }
      }),
    );
  }
}

function deactivate() {
  for (const child of children) child.kill();
}
module.exports = { activate, deactivate };
