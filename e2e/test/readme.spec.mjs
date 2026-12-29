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
  expect(logs.some((line) => line.includes('{"shot":"left"}'))).toBe(true);
  expect(logs.some((line) => line.includes('{"x":4,"y":7}'))).toBe(true);
});

test("a page whose origin is not given to the server is told what to check", async ({ page }) => {
  publish("origin.html", `<!doctype html><html><body><script src="http://localhost:7878/lobby.js"></script></body></html>`);
  await page.goto("http://127.0.0.1:8000/generated/origin.html");
  const message = await page.evaluate(() => lobby.join("snake").then(() => "joined", (error) => error.message));
  expect(message).toContain("--origin");
  expect(message).toContain("http://127.0.0.1:8000");
});
