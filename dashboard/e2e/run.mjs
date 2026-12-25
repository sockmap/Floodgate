import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { chromium } from "playwright-core";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../..");
const shots = resolve(process.argv[2] ?? join(here, "shots"));
const PROXY = 41000;
const ADMIN = 41001;
const UPSTREAM = 41002;
const program = join(root, "target/release", process.platform === "win32" ? "floodgate.exe" : "floodgate");
const dashboard = `http://127.0.0.1:${ADMIN}/`;

const settings = `
[server]
listen = "127.0.0.1:${PROXY}"
[upstream]
url = "http://127.0.0.1:${UPSTREAM}"
[limits]
requests_per_second = 40
burst = 40
[timeouts]
headers = "1s"
[bans]
strikes = 150
window = "5s"
first = "2m"
[admin]
listen = "127.0.0.1:${ADMIN}"
`;

function get(source, agent) {
  return new Promise((done) => {
    const options = { host: "127.0.0.1", port: PROXY, localAddress: source, agent };
    http
      .get(options, (response) => response.resume().on("end", () => done(response.statusCode)))
      .on("error", () => done(0));
  });
}

async function visit(source, count, pause) {
  const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
  const statuses = [];
  for (let index = 0; index < count; index += 1) {
    statuses.push(await get(source, agent));
    await sleep(pause);
  }
  agent.destroy();
  return statuses;
}

async function openSlowConnection(source) {
  const socket = net.connect({ host: "127.0.0.1", port: PROXY, localAddress: source });
  socket.on("error", () => {});
  socket.write("GET / HTTP/1.1\r\nHost: shop\r\nX-Slow: ");
  const drip = setInterval(() => socket.write("x"), 100);
  await new Promise((closed) => socket.on("close", closed));
  clearInterval(drip);
}

async function waitForAdmin() {
  for (let attempt = 0; attempt < 100; attempt += 1) {
    const ready = await fetch(`${dashboard}healthz`).then(
      (response) => response.ok,
      () => false,
    );
    if (ready) return;
    await sleep(50);
  }
  throw new Error("floodgate did not start");
}

async function drive(page, stopProxy) {
  await page.goto(dashboard);
  await page.getByText("Nobody is banned").waitFor();
  await page.screenshot({ path: join(shots, "empty.png"), fullPage: true });

  const visitors = [
    visit("127.0.0.3", 100, 80),
    visit("127.0.0.4", 60, 130),
    visit("127.0.0.5", 40, 200),
  ];
  const flood = sleep(2500).then(() =>
    Promise.all([1, 2, 3, 4].map(() => visit("127.0.0.2", 175, 4))),
  );
  const slow = [openSlowConnection("127.0.0.6"), openSlowConnection("127.0.0.6")];
  const results = await Promise.all(visitors);
  const flooded = (await flood).flat();
  await Promise.all(slow);

  assert.ok(results.flat().every((status) => status === 200), "a visitor was turned away");
  assert.ok(flooded.includes(429) && flooded.includes(403), "the flood was not limited and banned");

  await page.getByRole("button", { name: "Lift the ban on 127.0.0.2" }).waitFor();
  await page.getByText("Slow headers: 127.0.0.6").first().waitFor();
  await page.screenshot({ path: join(shots, "desktop.png"), fullPage: true });

  await page.getByRole("img", { name: /Line chart/ }).focus();
  await page.keyboard.press("ArrowLeft");
  await page.getByText("1 s ago").waitFor();

  await page.getByRole("button", { name: "Ban an address" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("IP address").fill("not an address");
  await page.keyboard.press("Enter");
  await dialog.getByRole("alert").waitFor();
  await sleep(300);
  await page.screenshot({ path: join(shots, "dialog.png") });
  await dialog.getByLabel("IP address").fill("127.0.0.7");
  await dialog.getByRole("button", { name: "Ban address" }).click();
  await dialog.waitFor({ state: "detached" });
  assert.equal(await get("127.0.0.7"), 403);

  await page.getByRole("button", { name: "Lift the ban on 127.0.0.7" }).click();
  await page.getByText("127.0.0.7 may connect again").waitFor();
  assert.equal(await get("127.0.0.7"), 200);

  await page.getByRole("button", { name: "Ban an address" }).click();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });

  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await page.screenshot({ path: join(shots, "dark.png"), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: join(shots, "mobile-dark.png"), fullPage: true });
  await page.emulateMedia({ colorScheme: "light" });
  await sleep(400);
  await page.screenshot({ path: join(shots, "mobile.png"), fullPage: true });
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  assert.equal(overflow, 0, "the page scrolls sideways at 390 px");

  await stopProxy();
  await page.getByText("Floodgate is not answering").waitFor();
  await page.screenshot({ path: join(shots, "lost.png") });
}

const work = mkdtempSync(join(tmpdir(), "floodgate-e2e-"));
mkdirSync(shots, { recursive: true });
const configuration = join(work, "floodgate.toml");
writeFileSync(configuration, settings);
const upstream = http.createServer((_, response) => response.end("hello from the shop"));
await new Promise((ready) => upstream.listen(UPSTREAM, "127.0.0.1", ready));
const proxy = spawn(program, ["run", "--config", configuration], { stdio: "ignore" });
const exited = new Promise((done) => proxy.on("exit", done));
const browser = await chromium.launch({ channel: "msedge", headless: true });

try {
  await waitForAdmin();
  const page = await browser.newPage({ viewport: { width: 1360, height: 900 } });
  const complaints = [];
  let stopping = false;
  page.on("pageerror", (error) => complaints.push(error.message));
  page.on("console", (message) => {
    const expected = stopping || message.text().includes("422");
    if (["error", "warning"].includes(message.type()) && !expected) complaints.push(message.text());
  });
  await drive(page, async () => {
    stopping = true;
    proxy.kill();
    await exited;
  });
  assert.deepEqual(complaints, []);
  process.stdout.write(`dashboard check passed, screenshots in ${shots}\n`);
} finally {
  await browser.close();
  proxy.kill();
  upstream.close();
  upstream.closeAllConnections();
  rmSync(work, { recursive: true, force: true });
}
