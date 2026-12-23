import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync, readFileSync, writeFileSync, mkdirSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { chromium } from "playwright";
import { promisify } from "node:util";
import { execFile, execFileSync } from "node:child_process";

function isolated(t) {
  const home=mkdtempSync(join(tmpdir(),"ragent-home-"));
  t.after(()=>rmSync(home,{recursive:true,force:true}));
  return {...process.env, HOME:home, USERPROFILE:home, OPENAI_API_KEY:"", ANTHROPIC_API_KEY:"", RAGENT_GUI_PASSWORD:randomUUID(),PLAYWRIGHT_BROWSERS_PATH:process.env.PLAYWRIGHT_BROWSERS_PATH || join(process.env.HOME,".cache/ms-playwright")};
}

// No real provider credentials, billable requests or user sessions.
test(
  "Ragent GUI: provider selection, auth isolation, browser permission and history",
  { timeout: 45000 },
  async (t) => {
    const workspace = mkdtempSync(join(tmpdir(), "ragent-gui-"));
    t.after(() => rmSync(workspace, { recursive: true, force: true }));
    const key = randomUUID();
    const env=isolated(t);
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
    const binary = resolve("target/debug", process.platform === "win32" ? "ragent.exe" : "ragent");
    const server = spawn(binary, ["--port", "0", "--config", resolve("config.toml")], {
      cwd: workspace,
      env: {
        ...env,
        RAGENT_CWD: workspace,
        RAGENT_API_KEY: randomUUID(),
        RAGENT_MODEL: "",
        RAGENT_BASE_URL: "",
        RAGENT_PROVIDER: "openai",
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
    await page.fill("#password",env.RAGENT_GUI_PASSWORD);
    await page.click("#submit");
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
    const marker = randomUUID();
    await submit(`/code backend durumu bildir ${key} api_key=${marker}`);
    await page.waitForSelector("#send:visible");
    assert.match(JSON.stringify(received.at(-1).body.system), /Backend/);
    for (const secret of [key, marker]) {
      assert.ok(!JSON.stringify(received.at(-1).body).includes(secret));
      assert.ok(!readFileSync(join(env.HOME,".ragent/ragent.db")).includes(secret));
    }
    await submit("/browser " + endpoint + "/document");
    await page.click("#allow");
    await page.waitForSelector("#send:visible");
    assert.match(await page.locator(".assistant").last().textContent(), /Tarayıcı çalışıyor/);
    assert.ok(!readFileSync(join(env.HOME,".ragent/ragent.db")).includes(key));
    const sessions=await (await page.request.get(url+"/api/sessions")).json();
    assert.equal(sessions.length,1);
    const detailResponse=await page.request.get(url+"/api/sessions/"+sessions[0].id);
    const detailText=await detailResponse.text();
    assert.ok(detailResponse.ok(),`oturum detayı alınamadı: HTTP ${detailResponse.status()}`);
    const detail=JSON.parse(detailText);
    assert.equal(detail.messages[1].text,"OpenAI test");
    await page.reload();
    await page.click("#model");
    assert.equal(await page.inputValue("#apiKey"), "");
    assert.equal(await page.locator("#profiles option").count(), 3);
    await page.click("#remove");
    assert.equal(await page.locator("#profiles option").count(), 2);
    assert.deepEqual(errors, []);
    server.kill();await once(server,"exit");
    const other = join(env.HOME, "another-project");
    mkdirSync(other);
    const restarted=spawn(binary,["--port","0","--config",resolve("config.toml")],{cwd:workspace,env:{...env,RAGENT_CWD:workspace,RAGENT_PROJECTS:other}});
    t.after(()=>restarted.kill());
    const newUrl=(await once(restarted.stdout,"data"))[0].toString().match(/http:\/\/127\.0\.0\.1:\d+/)[0];
    const headers={Authorization:`Bearer ${env.RAGENT_GUI_PASSWORD}`};
    const restored=await (await fetch(newUrl+"/api/sessions/"+sessions[0].id,{headers})).json();
    assert.deepEqual(restored.messages,detail.messages);
    await page.goto(newUrl);
    if (await page.locator("#password").count()) {
      await page.fill("#password",env.RAGENT_GUI_PASSWORD);
      await page.click("#submit");
    }
    await page.waitForSelector("#agent.online");
    await page.setViewportSize({width:1280,height:900});
    await page.click("#rolesBtn");
    await page.waitForFunction(() => document.querySelector("#roleList").options.length >= 13);
    await page.click("#roleNew");
    await page.fill("#roleName", "1bad");
    await page.click("#rolesSave");
    assert.match(await page.textContent("#rolesHint"), /harfle başlamalı/);
    await page.fill("#roleName", "qa-custom");
    await page.fill("#rolePrompt", "Verify custom routing");
    await page.selectOption("#roleProvider", "openai");
    await page.fill("#roleBaseUrl", endpoint + "/v1");
    await page.fill("#roleModel", "custom-model");
    const saved = page.waitForResponse(r => r.url().includes("/api/settings") && r.request().method() === "POST");
    await page.click("#rolesSave");
    assert.equal((await saved).status(), 200);
    await page.waitForFunction(() => document.querySelector("#roleList").value === "qa-custom");
    await page.click("#roleRun");
    assert.match(await page.inputValue("#prompt"), /^\/code qa-custom /);
    await page.locator("#prompt").pressSequentially("inspect");
    await page.press("#prompt", "Enter");
    await page.waitForSelector("#send:visible");
    assert.equal(received.at(-1).body.model, "custom-model");
    assert.match(received.at(-1).body.messages[0].content, /^Rol: qa-custom\..*Verify custom routing/);
    assert.match(readFileSync(join(workspace, ".ragent/agents/qa-custom/CHANGE.md"), "utf8"), /OpenAI test/);
    await page.selectOption("#project",other);
    await page.click("#history");
    await page.getByText("Henüz kayıtlı sohbet yok.",{exact:true}).waitFor();
    const inaccessible = await page.request.get(newUrl+"/api/sessions/"+sessions[0].id+"?project="+encodeURIComponent(other));
    assert.equal(inaccessible.status(),404);
    const otherSettings = await page.request.get(newUrl+"/api/settings?project="+encodeURIComponent(other));
    assert.ok(!Object.hasOwn((await otherSettings.json()).roles,"qa-custom"));
    assert.deepEqual(errors, []);
  },
);

test("Parolalı arayüz: oturum, kaynak denetimi ve HttpOnly çerez", { timeout: 20000 }, async (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "ragent-auth-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const password = randomUUID();
  const server = spawn(resolve("target/debug", process.platform === "win32" ? "ragent.exe" : "ragent"),
    ["--port", "0", "--config", resolve("config.toml")], {
      cwd, env: { ...isolated(t), RAGENT_CWD: cwd, RAGENT_GUI_PASSWORD: password, RAGENT_GUI_HOST: "127.0.0.1" },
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
  assert.equal((await page.request.get(url+"/api/sessions?project="+encodeURIComponent(tmpdir()))).ok(),false);
  mkdirSync(join(cwd,"src"));writeFileSync(join(cwd,"src/example.rs"),"fn example() {}\n");
  const preview=await page.request.post(url+"/api/index",{data:{action:"preview",paths:["src"]}});
  assert.equal((await preview.json()).count,1);
  assert.equal((await page.request.post(url+"/api/index",{data:{action:"delete"}})).ok(),false);
});

test("CLI: delegation, plan handoff, tester retries and evidence", { timeout: 30000 }, async (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "ragent-goal-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  let rounds = 0, docs = 0, noEvidence = false;
  const env=isolated(t);
  const config=join(env.HOME,"test.toml");
  writeFileSync(config,'[permissions]\nmode="delegated"\nallowlist=["exit 0","exit 1","node --test"]\nwrite="auto"\n');
  const call = (name, args) => ({ tool_calls: [{ type: "function", id: "call1", function: { name, arguments: JSON.stringify(args) } }] });
  const api = createServer(async (req, res) => {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const { messages } = JSON.parse(raw);
    const system = messages[0].content;
    const task = messages[1].content;
    let message;
    if (system.startsWith("Rol: manager.")) {
      if (messages.length === 2) message = call("ask_agent", { role: "backend", task: "child" });
      else message = { content: `parent: ${messages.at(-1).content}` };
    } else if (task === "ask_agent") {
      message={content:"bulgu"};
    } else if (task === "child") {
      message = { content: system.includes("Salt-okunur") ? "readonly" : "implementation" };
    } else if (system.startsWith("Rol: planner.")) {
      message = { content: JSON.stringify({ contracts: "GET /health", tasks: [{ role: "backend", task: "add route" }] }) };
    } else if (system.startsWith("Rol: backend.")) {
      assert.match(task, /GET \/health/);
      assert.match(task, /add route/);
      if (rounds === 1 && !noEvidence) assert.match(task, /missing route/);
      message = { content: "route report" };
    } else if (system.startsWith("Rol: security.")) {
      message={content:"PASS\nchecked"};
    } else if (system.startsWith("Rol: tester.")) {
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
  const cli = (prompt) => promisify(execFile)(resolve("target/debug", process.platform === "win32" ? "ragent.exe" : "ragent"),
    ["--exec", "auto", "--config", config, prompt], {
      cwd, timeout: 10000, env: { ...env, RAGENT_CWD: cwd, RAGENT_ROOT: cwd, RAGENT_API_KEY: "", RAGENT_PROVIDER: "openai",
        RAGENT_BASE_URL: `http://127.0.0.1:${api.address().port}/v1`, RAGENT_MODEL: "mock" },
    });
  assert.match((await cli("/ask ask_agent")).stdout, /parent: readonly/);
  await assert.rejects(cli("/code manager delegate_task"),/Manager uygulama uzmanı olamaz/);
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

test("Goal: two worktrees, real failing test, repair, review and merge",{timeout:45000},async t=>{
  const env=isolated(t),cwd=join(env.HOME,"project");mkdirSync(cwd);
  const git=(...args)=>execFileSync("git",args,{cwd,env,encoding:"utf8"});
  git("init","-q");writeFileSync(join(cwd,"health.test.js"),`require('node:assert').equal(require('./api'),42);`);
  git("add","health.test.js");git("-c","user.name=test","-c","user.email=test@example.org","commit","-qm","fixture");
  writeFileSync(join(cwd,"local.txt"),"unrelated");
  const config=join(env.HOME,"test.toml");writeFileSync(config,'[permissions]\nmode="delegated"\nallowlist=["node --test"]\nwrite="auto"\n');
  const paths=new Set(),proof=[],checks=new Set();
  const api=createServer(async(req,res)=>{
    let raw="";for await(const chunk of req)raw+=chunk;
    const {messages}=JSON.parse(raw),system=messages[0].content,role=system.match(/^Rol: (\w+)\./)[1];
    const task=messages[1].content,first=messages.length===2;
    let message={content:"report"};
    const call=(name,args)=>({tool_calls:[{id:"call",type:"function",function:{name,arguments:JSON.stringify(args)}}]});
    if(role==="planner")message={content:JSON.stringify({contracts:"api",tasks:[{id:"server",role:"backend",task:"build api",files:["api.js"]},{id:"ui",role:"frontend",task:"build ui",files:["ui.js"]}]})};
    if(["frontend","backend"].includes(role)&&first){
      const dir=system.match(/Dizin: (.+?)\. OS:/)[1];paths.add(dir);
      assert.notEqual(dir,cwd);assert.ok(existsSync(join(dir,".git")));
      if(role==="backend")message=task.includes("fix-42")?call("edit",{path:"api.js",old:"41",new:"42"}):call("write",{path:"api.js",content:"module.exports=41;"});
      else if(!existsSync(join(dir,"ui.js")))message=call("write",{path:"ui.js",content:"// ui"});
    }
    if(role==="tester"){
      if(first)message=call("run",{cmd:"node --test"});
      else {const pass=messages.at(-1).content.endsWith("exit: 0");proof.push(pass);message={content:pass?"PASS":"FAIL\nserver fix-42"};}
    }
    if(["reviewer","security"].includes(role)){checks.add(role);message=first?call("read",{path:"api.js"}):{content:"PASS\nreviewed api"};}
    res.setHeader("content-type","application/json");res.end(JSON.stringify({choices:[{message}]}));
  });api.listen(0,"127.0.0.1");await once(api,"listening");t.after(()=>api.close());
  await promisify(execFile)(resolve("target/debug/ragent"),["--config",config,"/goal api"],{cwd,timeout:35000,env:{...env,RAGENT_CWD:cwd,RAGENT_MODEL:"test",RAGENT_BASE_URL:`http://127.0.0.1:${api.address().port}/v1`}});
  assert.deepEqual(proof,[false,true]);assert.equal(checks.size,2);assert.ok(paths.size>=3);
  assert.equal(readFileSync(join(cwd,"api.js"),"utf8"),"module.exports=42;");
  assert.equal(readFileSync(join(cwd,"ui.js"),"utf8"),"// ui");
  assert.equal(readFileSync(join(cwd,"local.txt"),"utf8"),"unrelated");
  assert.equal(git("worktree","list","--porcelain").match(/^worktree /gm).length,1);
});

test("Merge conflicts: preserve dependencies and bound retries in Goal and Code", { timeout: 45000 }, async t => {
  const env = isolated(t), cwd = join(env.HOME, "project");
  mkdirSync(cwd);
  const git = (...args) => execFileSync("git", args, { cwd, env, encoding: "utf8" });
  const file = join(cwd, "api.js");
  git("init", "-q");
  writeFileSync(file, "initial\n");
  git("add", "api.js");
  git("-c", "user.name=test", "-c", "user.email=test@example.org", "commit", "-qm", "fixture");
  const config = join(env.HOME, "test.toml");
  writeFileSync(config, '[permissions]\nmode="delegated"\nallowlist=["exit 0"]\nwrite="auto"\n');
  let attempts = 0, persistent = false, dependent = 0;
  const call = (name, args) => ({ tool_calls: [{ type: "function", id: "call", function: { name, arguments: JSON.stringify(args) } }] });
  const api = createServer(async (req, res) => {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const { messages } = JSON.parse(raw);
    const role = messages[0].content.match(/^Rol: (\w+)\./)[1];
    let message = { content: "PASS" };
    if (role === "planner") message = { content: JSON.stringify({ tasks: [
      { id: "server", role: "backend", task: "api", files: ["api.js"], criteria: ["preserve-scope"] },
      { id: "client", dependencies: ["server"], role: "frontend", task: "consume", files: ["ui.js"] },
    ] }) };
    if (role === "backend" && messages.length === 2) {
      const old = readFileSync(file, "utf8");
      attempts++;
      // Change the caller's file after the worktree snapshot, before Core applies the patch.
      if (persistent || attempts === 1) writeFileSync(file, `external-${attempts}\n`);
      message = call("edit", { path: "api.js", old, new: persistent ? "retry\n" : "fixed\n" });
    }
    if (role === "frontend") {
      assert.equal(readFileSync(file, "utf8"), "fixed\n");
      assert.match(messages[1].content, /server: backend: PASS/);
      dependent++;
    }
    if (role === "tester" && messages.length === 2) message = call("run", { cmd: "exit 0" });
    res.end(JSON.stringify({ choices: [{ message }] }));
  });
  api.listen(0, "127.0.0.1");
  await once(api, "listening");
  t.after(() => api.close());
  const run = prompt => promisify(execFile)(resolve("target/debug/ragent"), ["--config", config, prompt], {
    cwd, timeout: 12000, env: { ...env, RAGENT_CWD: cwd, RAGENT_MODEL: "test", RAGENT_BASE_URL: `http://127.0.0.1:${api.address().port}/v1` },
  });
  await run("/goal api");
  assert.equal(attempts, 2);
  assert.equal(dependent, 1);
  persistent = true;
  for (const [prompt, limit] of [["/goal api", 3], ["/code backend api", 2]]) {
    attempts = 0;
    await assert.rejects(run(prompt), /Çakışma düzeltmesi sınırı/);
    assert.equal(attempts, limit);
    assert.equal(dependent, 1);
    assert.equal(readFileSync(file, "utf8"), `external-${limit}\n`);
    assert.equal(git("worktree", "list", "--porcelain").match(/^worktree /gm).length, 1);
  }
});
