import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync, readFileSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { chromium } from "playwright";
import { promisify } from "node:util";
import { execFile } from "node:child_process";

// No real provider credentials, billable requests or user sessions.
test(
  "Fox GUI: provider selection, auth isolation, browser permission and history",
  { timeout: 45000 },
  async (t) => {
    const workspace = mkdtempSync(join(tmpdir(), "fox-gui-"));
    t.after(() => rmSync(workspace, { recursive: true, force: true }));
    const key = randomUUID();
    const received = [];
    const api = createServer(async (req, res) => {
      if (req.url === "/document") {
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        return res.end("<title>Yerel test</title><body>Tarayıcı çalışıyor</body>");
      }
      let raw = "";
      for await (const chunk of req) raw += chunk;
      received.push({ path: req.url, headers: req.headers, body: raw && JSON.parse(raw) });
      res.setHeader("Content-Type", "application/json");
      if (req.url.startsWith("/v1/models")) return res.end(JSON.stringify({ data: [{ id: "example" }] }));
      if (req.url === "/v1/messages")
        return res.end(
          JSON.stringify({
            type: "message",
            role: "assistant",
            content: [{ type: "text", text: "Anthropic test" }],
            stop_reason: "end_turn",
            usage: { input_tokens: 10, output_tokens: 2 },
          }),
        );
      res.end(JSON.stringify({ choices: [{ message: { role: "assistant", content: "OpenAI test" } }] }));
    });
    api.listen(0, "127.0.0.1");
    await once(api, "listening");
    t.after(() => api.close());
    const endpoint = `http://127.0.0.1:${api.address().port}`;
    const binary = resolve("target/debug", process.platform === "win32" ? "fox.exe" : "fox");
    const server = spawn(binary, ["--port", "0", "--config", resolve("config.toml")], {
      cwd: workspace,
      env: {
        ...process.env,
        FOX_CWD: workspace,
        FOX_API_KEY: randomUUID(),
        FOX_GUI_PASSWORD: "",
        FOX_MODEL: "",
        FOX_BASE_URL: "",
        FOX_PROVIDER: "openai",
      },
    });
    t.after(() => server.kill());
    const [line] = await once(server.stdout, "data");
    const url = line.toString().match(/http:\/\/127\.0\.0\.1:\d+/)[0];
    assert.equal(
      (await fetch(url + "/api/status", { headers: { origin: "https://example.org" } })).status,
      403,
    );
    const browser = await chromium.launch();
    t.after(() => browser.close());
    const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
    page.setDefaultTimeout(10000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.goto(url);
    await page.waitForSelector("#agent.online");
    const submit = async (text) => {
      await page.fill("#prompt", text);
      await page.press("#prompt", "Enter");
    };
    for (const provider of ["openai", "anthropic"]) {
      await page.click("#model");
      await page.selectOption("#provider", provider);
      await page.fill("#endpoint", endpoint + "/v1");
      assert.equal(await page.inputValue("#apiKey"), "");
      if (provider === "openai") {
        await page.click("#refresh");
        await page.waitForFunction(() => document.querySelector("#models").children.length === 1);
        assert.ok(!received[0].headers.authorization);
      }
      await page.fill("#apiKey", key);
      await page.click("#refresh");
      await page.waitForSelector("#refresh:enabled");
      await page.fill("#modelInput", "example");
      await page.click("#save");
      await submit("hello");
      await page.waitForSelector("#send:visible");
      assert.equal(
        await page.locator(".assistant").last().textContent(),
        provider === "openai" ? "OpenAI test" : "Anthropic test",
      );
      const last = received.at(-1);
      assert.equal(last.body.model, "example");
      assert.equal(last.path, provider === "openai" ? "/v1/chat/completions" : "/v1/messages");
      for (const { headers } of received.slice(-2)) {
        if (provider === "openai")
          assert.ok(headers.authorization === `Bearer ${key}` && !headers["x-api-key"]);
        else
          assert.ok(headers["x-api-key"] === key && headers["anthropic-version"] && !headers.authorization);
      }
    }
    assert.ok(!(await page.evaluate(() => JSON.stringify(localStorage))).includes(key));
    await submit("/ask projeyi incele");
    await page.waitForSelector("#send:visible");
    const ask = received.at(-1).body;
    assert.match(JSON.stringify(ask.system), /Manager/);
    assert.ok(ask.tools.some((tool) => tool.name === "ask_agent"));
    assert.ok(!ask.tools.some((tool) => ["write_shared", "delegate_task", "run"].includes(tool.name)));
    await submit("/code backend durumu bildir");
    await page.waitForSelector("#send:visible");
    assert.match(JSON.stringify(received.at(-1).body.system), /Backend/);
    await submit("/browser " + endpoint + "/document");
    await page.click("#allow");
    await page.waitForSelector("#send:visible");
    assert.match(await page.locator(".assistant").last().textContent(), /Tarayıcı çalışıyor/);
    const sessions = join(workspace, ".agent", "sessions");
    assert.ok(
      readdirSync(sessions).every((file) => !readFileSync(join(sessions, file), "utf8").includes(key)),
    );
    await page.reload();
    await page.click("#model");
    assert.equal(await page.inputValue("#apiKey"), "");
    assert.equal(await page.locator("#profiles option").count(), 3);
    await page.click("#remove");
    assert.equal(await page.locator("#profiles option").count(), 2);
    assert.deepEqual(errors, []);
  },
);

test("Parolalı arayüz: oturum, kaynak denetimi ve HttpOnly çerez", { timeout: 20000 }, async (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "fox-auth-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const password = randomUUID();
  const server = spawn(resolve("target/debug", process.platform === "win32" ? "fox.exe" : "fox"),
    ["--port", "0", "--config", resolve("config.toml")], {
      cwd, env: { ...process.env, FOX_CWD: cwd, FOX_GUI_PASSWORD: password, FOX_GUI_HOST: "127.0.0.1" },
    });
  t.after(() => server.kill());
  const [line] = await once(server.stdout, "data");
  const url = line.toString().match(/http:\/\/127\.0\.0\.1:\d+/)[0];
  assert.equal((await fetch(url + "/api/status")).status, 401);
  assert.equal((await fetch(url + "/api/status", { headers: { Authorization: `Bearer ${password}` } })).status, 200);
  assert.equal((await fetch(url + "/api/login", {
    method: "POST", headers: { origin: "https://example.org", "content-type": "application/json" },
    body: JSON.stringify({ password }),
  })).status, 403);
  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage();
  await page.goto(url);
  await page.fill("#password", password);
  await page.click("#submit");
  await page.waitForSelector("#agent.online");
  const cookie = (await page.context().cookies()).find((c) => c.name === "ragent_session");
  assert.ok(cookie?.httpOnly && cookie.sameSite === "Strict");
  assert.equal(await page.evaluate(() => document.cookie), "");
});

test("CLI: delegation, plan handoff, tester retries and evidence", { timeout: 30000 }, async (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "fox-goal-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  let rounds = 0, docs = 0, noEvidence = false;
  const call = (name, args) => ({ tool_calls: [{ type: "function", id: "call1", function: { name, arguments: JSON.stringify(args) } }] });
  const api = createServer(async (req, res) => {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const { messages } = JSON.parse(raw);
    const system = messages[0].content;
    const task = messages[1].content;
    let message;
    if (system.includes("Manager")) {
      if (messages.length === 2) message = call(task, { role: "backend", task: "child" });
      else message = { content: `parent: ${messages.at(-1).content}` };
    } else if (task === "child") {
      message = { content: system.includes("Salt-okunur") ? "readonly" : "implementation" };
    } else if (system.includes("Planner")) {
      message = { content: JSON.stringify({ contracts: "GET /health", tasks: [{ role: "backend", task: "add route" }] }) };
    } else if (system.includes("Backend")) {
      assert.match(task, /GET \/health/);
      assert.match(task, /add route/);
      if (rounds === 1 && !noEvidence) assert.match(task, /missing route/);
      message = { content: "route report" };
    } else if (system.includes("Tester")) {
      assert.match(task, /route report/);
      if (messages.length === 2) rounds++;
      if (noEvidence) message = { content: "PASS" };
      else if (messages.length === 2) message = call("run", { cmd: rounds === 1 ? "exit 1" : "exit 0" });
      else message = { content: rounds === 1 ? "FAIL\nmissing route" : "PASS\nroute verified" };
    } else {
      assert.match(system, /Docs/);
      assert.match(task, /route verified/);
      docs++;
      message = { content: "final report" };
    }
    res.setHeader("Content-Type", "application/json");
    res.end(JSON.stringify({ choices: [{ message }] }));
  });
  api.listen(0, "127.0.0.1");
  await once(api, "listening");
  t.after(() => api.close());
  const cli = (prompt) => promisify(execFile)(resolve("target/debug", process.platform === "win32" ? "fox.exe" : "fox"),
    ["--exec", "auto", "--config", resolve("config.toml"), prompt], {
      cwd, timeout: 10000, env: { ...process.env, FOX_CWD: cwd, FOX_RAGENT_ROOT: cwd, FOX_API_KEY: "", FOX_PROVIDER: "openai",
        FOX_BASE_URL: `http://127.0.0.1:${api.address().port}/v1`, FOX_MODEL: "mock" },
    });
  assert.match((await cli("/ask ask_agent")).stdout, /parent: readonly/);
  assert.match((await cli("/code manager delegate_task")).stdout, /parent: implementation/);
  await cli("/goal health");
  assert.equal(rounds, 2);
  assert.equal(docs, 1);
  assert.match(readFileSync(join(cwd, ".ragent/CHANGE.md"), "utf8"), /final report/);
  rounds = 0;
  noEvidence = true;
  await assert.rejects(cli("/goal health"), /3 turda başarıyı doğrulamadı/);
  assert.equal(rounds, 3);
  assert.equal(docs, 1);
});
