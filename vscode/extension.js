const vscode = require("vscode");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawn } = require("node:child_process");
const { setTimeout: delay } = require("node:timers/promises");

const children = new Set();
const home = path.join(os.homedir(), ".ragent");
const config = path.join(home, "config.toml");
const MODES = { ask: "Ask", code: "Code", goal: "Goal" };

function settings() {
  return vscode.workspace.getConfiguration("ragent");
}

function binaryPath() {
  return (
    settings().get("binary") ||
    path.join(home, "bin", process.platform === "win32" ? "fox.exe" : "fox")
  );
}

// Returns the GUI base URL: ragent.url when set, otherwise the local port.
function guiUrl() {
  const url = (settings().get("url") || "").trim();
  if (url) {
    try {
      const parsed = new URL(url);
      const local = ["localhost", "127.0.0.1", "[::1]"].includes(parsed.hostname);
      if (parsed.username || parsed.password || parsed.search || parsed.hash ||
          !(parsed.protocol === "https:" || (local && parsed.protocol === "http:"))) throw Error();
    } catch {
      throw Error('ragent.url geçersiz. Örnek: "http://127.0.0.1:4321"');
    }
    return url.replace(/\/+$/, "");
  }
  const port = settings().get("port", 4321);
  if (!Number.isInteger(port) || port < 1 || port > 65535)
    throw Error("ragent.port 1-65535 aralığında bir sayı olmalı.");
  return `http://127.0.0.1:${port}`;
}

function secretKey() {
  return `ragent.token:${new URL(guiUrl()).origin}`;
}

async function storedToken(context) {
  try {
    return (await context.secrets.get(secretKey())) || "";
  } catch {
    return "";
  }
}

function start(cwd, args, output) {
  const binary = binaryPath();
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
  try {
    const real = fs.realpathSync.native(folder);
    return process.platform === "win32" ? real.replace(/^\\\\\?\\/, "").toLowerCase() : real;
  } catch {
    return folder;
  }
}

// Probes <base>/api/status. Returns { reachable, status } or throws a clear error.
async function probe(base, token) {
  const headers = token ? { Authorization: "Bearer " + token } : {};
  let response;
  try {
    response = await fetch(base + "/api/status", {
      signal: AbortSignal.timeout(1500),
      redirect: "error",
      headers,
    });
  } catch (error) {
    if (error.cause?.code === "ECONNREFUSED") return { reachable: false };
    throw Error(
      `${base} adresine ulaşılamadı. Fox sunucusunun çalıştığından ve ragent.url / ragent.port ayarlarının doğru olduğundan emin olun.`,
    );
  }
  if (response.status === 401 || response.status === 403)
    throw Error(
      "Fox erişimi reddetti. \"Ragent: Arayüz Token'ı\" komutuyla arayüz parolasını girin.",
    );
  const status = await response.json().catch(() => null);
  if (!response.ok || status?.app !== "ragent" || !status.workspacePath)
    throw Error(`${base} adresinde Fox arayüzü değil, başka bir uygulama çalışıyor.`);
  return { reachable: true, status };
}

async function open(context, cwd, output, external) {
  const base = guiUrl();
  const token = await storedToken(context);
  // A custom ragent.url points at a server we do not manage: never spawn for it.
  const managed = !(settings().get("url") || "").trim();

  async function ready() {
    const result = await probe(base, token);
    if (!result.reachable) return false;
    if (managed && canonical(result.status.workspacePath) !== canonical(cwd))
      throw Error(
        "Fox başka bir projede çalışıyor. ragent.port ayarını değiştirin veya diğer Fox oturumunu kapatın.",
      );
    return true;
  }

  if (!(await ready())) {
    if (!managed)
      throw Error(
        `Ragent arayüzü ${base} adresinde yanıt vermiyor. Sunucuyu başlatın veya ragent.url ayarını kontrol edin.`,
      );
    const child = start(cwd, ["--port", String(settings().get("port", 4321))], output);
    try {
      const end = Date.now() + 10000;
      while (!(await ready())) {
        if (!children.has(child) || Date.now() >= end)
          throw Error(
            "Fox başlatılamadı (sunucu 10 saniye içinde hazır olmadı). Ragent çıktı kanalını kontrol edin.",
          );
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

// Resolves a trusted, local workspace folder; returns null when the user cancels.
async function pickFolder() {
  if (!vscode.workspace.isTrusted)
    throw Error("Çalışma alanı güvenilmiyor. Fox sadece güvenilen yerel projelerde çalışır.");
  const root = vscode.workspace.workspaceFolders;
  if (!root?.length) throw Error("Fox için önce bir proje klasörü açın.");
  const editor = vscode.window.activeTextEditor;
  const current = editor && vscode.workspace.getWorkspaceFolder(editor.document.uri);
  const folder =
    current || (root.length === 1 ? root[0] : await vscode.window.showWorkspaceFolderPick());
  if (!folder) return null;
  if (!["file", "vscode-remote"].includes(folder.uri.scheme))
    throw Error("Yerel dosya sistemi gerekli.");
  return { cwd: folder.uri.fsPath, editor, current };
}

async function runPrompt(cwd, prompt, output) {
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
}

function activate(context) {
  const output = vscode.window.createOutputChannel("Ragent");
  context.subscriptions.push(output);

  for (const action of ["open", "external"]) {
    context.subscriptions.push(
      vscode.commands.registerCommand(`ragent.${action}`, async () => {
        try {
          const picked = await pickFolder();
          if (!picked) return;
          await open(context, picked.cwd, output, action === "external");
        } catch (error) {
          vscode.window.showErrorMessage(error.message);
        }
      }),
    );
  }

  // Semantic search (existing behavior, kept as "/search").
  context.subscriptions.push(
    vscode.commands.registerCommand("ragent.search", async () => {
      await searchPrompt("search", "Bekko ile kodda ara");
    }),
  );

  // Hybrid code search for the planned multi-agent backend ("/search_code").
  context.subscriptions.push(
    vscode.commands.registerCommand("ragent.searchCode", async () => {
      await searchPrompt("search_code", "Hibrit kod araması (Bekko + metin)");
    }),
  );

  async function searchPrompt(command, title) {
    try {
      const picked = await pickFolder();
      if (!picked) return;
      const { cwd, editor, current } = picked;
      const value =
        current && editor && !editor.selection.isEmpty
          ? editor.document.getText(editor.selection).slice(0, 500)
          : "";
      const query = await vscode.window.showInputBox({ title, value });
      if (!query?.trim()) return;
      await runPrompt(cwd, `/${command} ${query.trim()}`, output);
    } catch (error) {
      vscode.window.showErrorMessage(error.message);
    }
  }

  // Index command (existing behavior, kept as "/index").
  context.subscriptions.push(
    vscode.commands.registerCommand("ragent.index", async () => {
      try {
        const picked = await pickFolder();
        if (!picked) return;
        await runPrompt(picked.cwd, "/index", output);
      } catch (error) {
        vscode.window.showErrorMessage(error.message);
      }
    }),
  );

  // Mode-aware chat for the planned .ragent multi-agent architecture.
  context.subscriptions.push(
    vscode.commands.registerCommand("ragent.chat", async () => {
      try {
        const picked = await pickFolder();
        if (!picked) return;
        const currentMode = settings().get("mode", "ask");
        const mode = await vscode.window.showQuickPick(
          Object.entries(MODES).map(([value, label]) => ({
            label,
            value,
            description: value === currentMode ? "varsayılan" : undefined,
          })),
          { title: "Ragent modu seçin", ignoreFocusOut: true },
        );
        if (!mode) return;
        const text = await vscode.window.showInputBox({
          title: `Ragent: ${mode.label} modu`,
          prompt: "Fox'a gönderilecek komutu yazın",
          ignoreFocusOut: true,
        });
        if (!text?.trim()) return;
        await runPrompt(picked.cwd, `/${mode.value} ${text.trim()}`, output);
      } catch (error) {
        vscode.window.showErrorMessage(error.message);
      }
    }),
  );

  // Secure token entry via VS Code SecretStorage (never logged).
  context.subscriptions.push(
    vscode.commands.registerCommand("ragent.login", async () => {
      try {
        const value = await vscode.window.showInputBox({
          title: "Fox arayüz token'ı",
          prompt: "Token gizli alana yazılır; ayar dosyasına veya loglara kaydedilmez.",
          password: true,
          ignoreFocusOut: true,
        });
        if (!value?.trim()) return;
        await context.secrets.store(secretKey(), value.trim());
        vscode.window.showInformationMessage("Fox token'ı güvenli şekilde kaydedildi.");
      } catch (error) {
        vscode.window.showErrorMessage(error.message);
      }
    }),
  );

  context.subscriptions.push(
    vscode.commands.registerCommand("ragent.logout", async () => {
      try {
        await context.secrets.delete(secretKey());
        vscode.window.showInformationMessage(
          "Bu sunucu için kaydedilmiş Fox token'ı silindi.",
        );
      } catch (error) {
        vscode.window.showErrorMessage(error.message);
      }
    }),
  );
}

function deactivate() {
  for (const child of children) child.kill();
}
module.exports = { activate, deactivate };
