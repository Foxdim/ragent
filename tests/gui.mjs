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
