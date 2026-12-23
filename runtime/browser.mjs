import { chromium } from "playwright";

let browser;
try {
  let input = "";
  process.stdin.setEncoding("utf8");
  for await (const chunk of process.stdin) input += chunk;
  const url = new URL(JSON.parse(input).url);
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) throw Error();
  browser = await chromium.launch();
  const context = await browser.newContext({ acceptDownloads: false, serviceWorkers: "block" });
  // Read only the explicitly approved origin, with a fresh browser context.
  await context.route("**/*", (route) => {
    const request = route.request();
    if (new URL(request.url()).origin !== url.origin || !["GET", "HEAD"].includes(request.method()))
      return route.abort();
    return route
      .fetch({ maxRedirects: 0 })
      .then((response) => {
        const location = response.headers().location;
        if (location && new URL(location, request.url()).origin !== url.origin) return route.abort();
        return route.fulfill({ response });
      })
      .catch(() => route.abort());
  });
  await context.routeWebSocket("**/*", (socket) => socket.close());
  const page = await context.newPage();
  const result = await page.goto(url.href, { waitUntil: "domcontentloaded", timeout: 30000 });
  const text = await page.locator("body").innerText({ timeout: 5000 });
  console.log(`HTTP ${result.status()} | ${await page.title()}\n${text.trim().slice(0, 5000)}`);
} catch {
  console.error("Sayfa açılamadı. HTTP(S) adresini ve Chromium kurulumunu kontrol edin.");
  process.exitCode = 1;
} finally {
  await browser?.close();
}
