import * as vscode from "vscode";
import * as fs from "node:fs";
import * as path from "node:path";
import * as os from "node:os";
import { spawn, ChildProcess } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";

const children = new Set<ChildProcess>();
const home = path.join(os.homedir(), ".ragent");
const config = path.join(home, "config.toml");
const MODES = { ask: "Ask", code: "Code", goal: "Goal" };

function settings() {
  return vscode.workspace.getConfiguration("ragent");
}

function binaryPath() {
  return (
    settings().get<string>("binary") ||
    path.join(home, "bin", process.platform === "win32" ? "ragent.exe" : "ragent")
  );
}

// Returns the GUI base URL: ragent.url when set, otherwise the local port.
function guiUrl() {
  const url = settings().get("url", "").trim();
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

async function storedToken(context:vscode.ExtensionContext) {
  try {
    return (await context.secrets.get(secretKey())) || "";
  } catch {
    return "";
  }
}

function start(cwd:string, args:string[], output:vscode.OutputChannel, password = "") {
  const binary = binaryPath();
  if (!path.isAbsolute(binary) || !fs.existsSync(binary) || !fs.existsSync(config)) {
    throw Error("Ragent kurulumu bulunamadı. Önce install.sh veya install.ps1 çalıştırın.");
  }
  const child = spawn(binary, ["--config", config, ...args], {
    cwd,
    windowsHide: true,
    shell: false,
    env: { ...process.env, RAGENT_CWD: cwd, ...(password ? {RAGENT_GUI_PASSWORD:password} : {}) },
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

function canonical(folder:string) {
  try {
    const real = fs.realpathSync.native(folder);
    return process.platform === "win32" ? real.replace(/^\\\\\?\\/, "").toLowerCase() : real;
  } catch {
    return folder;
  }
}

// Probes <base>/api/status. Returns { reachable, status } or throws a clear error.
async function probe(base:string, token:string) {
  const headers:Record<string,string> = token ? { Authorization: "Bearer " + token } : {};
  let response;
  try {
    response = await fetch(base + "/api/status", {
      signal: AbortSignal.timeout(8000),
      redirect: "error",
      headers,
    });
  } catch (error) {
    if (error.cause?.code === "ECONNREFUSED") return { reachable: false };
    throw Error(
      `${base} adresine ulaşılamadı. Ragent sunucusunun çalıştığından ve ragent.url / ragent.port ayarlarının doğru olduğundan emin olun.`,
    );
  }
  if (response.status === 401 || response.status === 403)
    throw Error(
      "Ragent erişimi reddetti. \"Ragent: Arayüz Token'ı\" komutuyla arayüz parolasını girin.",
    );
  const status = await response.json().catch(() => null);
  if (!response.ok || status?.app !== "ragent" || !status.workspacePath)
    throw Error(`${base} adresinde Ragent arayüzü değil, başka bir uygulama çalışıyor.`);
  return { reachable: true, status };
}

async function open(context:vscode.ExtensionContext, cwd:string, output:vscode.OutputChannel, external:boolean) {
  const base = guiUrl();
  const token = await storedToken(context);
  // A custom ragent.url points at a server we do not manage: never spawn for it.
  const managed = !settings().get("url", "").trim();

  async function ready() {
    const result = await probe(base, token);
    if (!result.reachable) return false;
    if (managed && canonical(result.status.workspacePath) !== canonical(cwd))
      throw Error(
        "Ragent başka bir projede çalışıyor. ragent.port ayarını değiştirin veya diğer Ragent oturumunu kapatın.",
      );
    return true;
  }

  if (!(await ready())) {
    if (!managed)
      throw Error(
        `Ragent arayüzü ${base} adresinde yanıt vermiyor. Sunucuyu başlatın veya ragent.url ayarını kontrol edin.`,
      );
    if (!token && !process.env.RAGENT_GUI_PASSWORD) throw Error("Önce Ragent: Arayüz Token'ı ile parola belirleyin.");
    const child = start(cwd, ["--port", String(settings().get("port", 4321))], output,token);
    try {
      const end = Date.now() + 10000;
      while (!(await ready())) {
        if (!children.has(child) || Date.now() >= end)
          throw Error(
            "Ragent başlatılamadı (sunucu 10 saniye içinde hazır olmadı). Ragent çıktı kanalını kontrol edin.",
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
    throw Error("Çalışma alanı güvenilmiyor. Ragent sadece güvenilen yerel projelerde çalışır.");
  const root = vscode.workspace.workspaceFolders;
  if (!root?.length) throw Error("Ragent için önce bir proje klasörü açın.");
  const editor = vscode.window.activeTextEditor;
  const current = editor && vscode.workspace.getWorkspaceFolder(editor.document.uri);
  const folder =
    current || (root.length === 1 ? root[0] : await vscode.window.showWorkspaceFolderPick());
  if (!folder) return null;
  if (!["file", "vscode-remote"].includes(folder.uri.scheme))
    throw Error("Yerel dosya sistemi gerekli.");
  return { cwd: folder.uri.fsPath, editor, current };
}

async function runPrompt(cwd:string, prompt:string, output:vscode.OutputChannel) {
  output.show(true);
  await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Notification, title: "Ragent: Bekko", cancellable: true },
    (_, token) =>
      new Promise<void>((resolve, reject) => {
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

export function activate(context:vscode.ExtensionContext) {
  const output = vscode.window.createOutputChannel("Ragent");
  context.subscriptions.push(output);
  context.subscriptions.push(vscode.commands.registerCommand("ragent.sessions",async()=>{
    try {
      const folder=await pickFolder(); if(!folder)return;
      const base=guiUrl(), token=await storedToken(context);
      const request=async (route:string)=>{
        const response=await fetch(base+route,{headers:{Authorization:`Bearer ${token}`},redirect:"error",signal:AbortSignal.timeout(10000)});
        if(!response.ok)throw Error(`Ragent HTTP ${response.status}: sunucuyu ve arayüz parolasını kontrol edin.`);
        return response.json();
      };
      const projects=await request("/api/projects") as {projects:string[]};
      const project=projects.projects.find(p=>canonical(p)===canonical(folder.cwd))??await vscode.window.showQuickPick(projects.projects,{title:"Ragent projesi"});
      if(!project)return;
      const query="?project="+encodeURIComponent(project);
      const rows=await request("/api/sessions"+query) as {id:string,title:string}[];
      if(!rows.length)return vscode.window.showInformationMessage("Bu projede konuşma yok.");
      const selected=await vscode.window.showQuickPick(rows.map(row=>({label:row.title,description:row.id})),{title:"Ragent konuşmaları"});
      if(!selected)return;
      const session=await request("/api/sessions/"+encodeURIComponent(selected.description)+query) as {messages:{role:string,text:string}[]};
      const doc=await vscode.workspace.openTextDocument({language:"plaintext",content:session.messages.map(m=>`${m.role}: ${m.text}`).join("\n\n")});
      await vscode.window.showTextDocument(doc);
    } catch(error){vscode.window.showErrorMessage(error.message);}
  }));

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

  async function searchPrompt(command:string, title:string) {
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
          prompt: "Ragent'a gönderilecek komutu yazın",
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
          title: "Ragent arayüz token'ı",
          prompt: "Token gizli alana yazılır; ayar dosyasına veya loglara kaydedilmez.",
          password: true,
          ignoreFocusOut: true,
        });
        if (!value?.trim()) return;
        await context.secrets.store(secretKey(), value.trim());
        vscode.window.showInformationMessage("Ragent token'ı güvenli şekilde kaydedildi.");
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
          "Bu sunucu için kaydedilmiş Ragent token'ı silindi.",
        );
      } catch (error) {
        vscode.window.showErrorMessage(error.message);
      }
    }),
  );
}

export function deactivate() {
  for (const child of children) child.kill();
}
