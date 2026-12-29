import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";

const pages = process.env.LOBBYBOX_E2E_PAGES ?? "/tmp/lobbybox-e2e-pages";

function publish(name, html) {
  mkdirSync(pages, { recursive: true });
  writeFileSync(`${pages}/${name}`, html);
}

function usageBlock() {
  const readme = readFileSync(new URL("../../README.md", import.meta.url), "utf8");
  const usage = readme.slice(readme.indexOf("## Usage"));
  const found = /```html\n([\s\S]*?)```/.exec(usage);
  if (!found) throw new Error("the Usage part of the README has no html block");
  return found[1];
}

test("the script of the README runs as it stands in the browser", async ({ page }) => {
  publish("readme.html", `<!doctype html><html><body>${usageBlock()}</body></html>`);
  const logs = [];
  const errors = [];
  page.on("console", async (message) => {
    const values = await Promise.all(message.args().map((argument) => argument.jsonValue().catch(() => null)));
    logs.push(JSON.stringify(values));
  });
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("http://localhost:8000/generated/readme.html");
  await expect.poll(() => logs.some((line) => line.includes("1840")), { timeout: 15000 }).toBe(true);
  expect(errors).toEqual([]);
  expect(logs.some((line) => /^\["[BCDFGHJKMPRSTXZ]{4}"\]$/.test(line))).toBe(true);
  expect(logs.some((line) => line.includes('{"x":4,"y":7}'))).toBe(true);
});

test("a page whose origin is not given to the server is told what to check", async ({ page }) => {
  publish("origin.html", `<!doctype html><html><body><script src="http://localhost:7878/lobby.js"></script></body></html>`);
  await page.goto("http://127.0.0.1:8000/generated/origin.html");
  const message = await page.evaluate(() => lobby.join("snake").then(() => "joined", (error) => error.message));
  expect(message).toContain("--origin");
  expect(message).toContain("http://127.0.0.1:8000");
});

test("a game that sends on every frame is slowed by the library and keeps its place", async ({ browser }) => {
  const context = await browser.newContext();
  const first = await context.newPage();
  await first.goto("http://localhost:8000/");
  await first.evaluate(async () => {
    window.room = await lobby.join("snake");
  });
  const code = await first.evaluate(() => window.room.code);
  const second = await context.newPage();
  await second.goto("http://localhost:8000/");
  await second.evaluate(async (code) => {
    window.room = await lobby.join("snake", { code });
    window.got = [];
    window.room.on("message", (from, data) => window.got.push(data.x));
    window.problems = [];
    window.room.on("problem", (type) => window.problems.push(type));
  }, code);
  await first.evaluate(
    () =>
      new Promise((done) => {
        let frame = 0;
        const timer = setInterval(() => {
          window.room.send({ x: frame });
          frame += 1;
          if (frame === 240) {
            clearInterval(timer);
            done();
          }
        }, 16);
      }),
  );
  await expect.poll(() => second.evaluate(() => window.got.at(-1)), { timeout: 5000 }).toBe(239);
  const count = await second.evaluate(() => window.got.length);
  expect(count).toBeLessThan(130);
  expect(count).toBeGreaterThan(40);
  expect(await first.evaluate(() => window.room.connected)).toBe(true);
  await context.close();
});
