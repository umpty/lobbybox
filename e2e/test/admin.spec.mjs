import { readFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

const data = process.env.LOBBYBOX_E2E_DATA ?? "/tmp/lobbybox-e2e";
const shots = process.env.LOBBYBOX_E2E_SHOTS ?? "/tmp/lobbybox-e2e-shots";
const admin = "http://127.0.0.1:7878/admin";

const key = () => readFileSync(`${data}/admin.key`, "utf8").trim();

async function signIn(page, value = key()) {
  if (process.env.LOBBYBOX_E2E_ADMIN_JS) {
    await page.route("**/admin/admin.js", (route) => route.fulfill({ contentType: "text/javascript", body: readFileSync(process.env.LOBBYBOX_E2E_ADMIN_JS, "utf8") }));
  }
  await page.goto(admin);
  await page.getByLabel("Key").fill(value);
  await page.getByRole("button", { name: "Open" }).click();
}

test("a wrong key is refused and the right one opens the page", async ({ page }) => {
  await signIn(page, "nonsense");
  await expect(page.getByRole("alert")).toHaveText("Wrong key");
  await expect(page.locator("#app")).toBeHidden();
  await signIn(page);
  await expect(page.locator("#app")).toBeVisible();
  await expect(page.locator("#figures dt").first()).toHaveText("Rooms open");
  await page.getByRole("button", { name: "Lock" }).click();
  await expect(page.getByLabel("Key")).toBeVisible();
  expect(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage, document.cookie]))).toBe('[{},{},""]');
});

test("rooms and scores show, and a score can be removed", async ({ page, browser }) => {
  const game = await browser.newContext();
  const player = await game.newPage();
  await player.goto("http://localhost:8000/");
  await player.getByRole("button", { name: "Create room" }).click();
  await expect(player.locator("#room-code")).toHaveText(/^[A-Z]{4}$/);
  const code = (await player.locator("#room-code").textContent()) ?? "";
  const value = 20 + Math.floor(Math.random() * 79);
  await player.evaluate((value) => lobby.score("taprace", value), value);
  await signIn(page);
  await expect(page.locator("#rooms-body tr").filter({ hasText: code })).toHaveCount(1);
  await page.getByRole("link", { name: "Scores" }).click();
  const withValue = page.locator("#scores-body tr").filter({ has: page.locator("td.num", { hasText: new RegExp(`^${value}$`) }) });
  const row = withValue.first();
  await expect(row).toBeVisible();
  const before = await withValue.count();
  const remove = row.getByRole("button");
  await remove.click();
  await expect(remove).toHaveText("Sure?");
  await page.waitForTimeout(700);
  await remove.click();
  await expect(withValue).toHaveCount(before - 1);
  await game.close();
});

for (const scheme of ["light", "dark"]) {
  for (const width of [390, 1024, 1440]) {
    test(`the page fits at ${width} wide in ${scheme} and has no accessibility violations`, async ({ page, browserName }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await page.setViewportSize({ width, height: 900 });
      await page.goto(admin);
      expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
      await page.screenshot({ path: `${shots}/${browserName}-${scheme}-${width}-gate.png` });
      await signIn(page);
      await expect(page.locator("#app")).toBeVisible();
      await expect(page.locator("#rooms-state, #rooms-body tr").first()).toBeVisible();
      expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
      const overflow = await page.evaluate(() => Math.max(document.body.scrollWidth, document.querySelector('main').scrollWidth) - window.innerWidth);
      expect(overflow).toBeLessThanOrEqual(0);
      await page.screenshot({ path: `${shots}/${browserName}-${scheme}-${width}-rooms.png`, fullPage: true });
      await page.getByRole("link", { name: "Scores" }).click();
      await expect(page.locator("#scores")).toBeVisible();
      await page.screenshot({ path: `${shots}/${browserName}-${scheme}-${width}-scores.png`, fullPage: true });
    });
  }
}

test("on a phone the score and its remove button are in view", async ({ page, browser }) => {
  const game = await browser.newContext();
  const player = await game.newPage();
  await player.goto("http://localhost:8000/");
  await player.evaluate(() => lobby.score("taprace", 11, { name: "Gentle Seal" })).catch(() => {});
  await page.setViewportSize({ width: 390, height: 800 });
  await signIn(page);
  await page.getByRole("link", { name: "Scores" }).click();
  const row = page.locator("#scores-body tr").first();
  await expect(row).toBeVisible();
  for (const target of [row.locator("td").first(), row.locator("td.num"), row.getByRole("button")]) {
    const box = await target.boundingBox();
    expect(box).not.toBeNull();
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(390);
  }
  await expect(page.getByRole("button", { name: /^Remove /i }).first()).toBeVisible();
  await game.close();
});

test("after a removal the figures follow and the focus stays in the table", async ({ page, browser }) => {
  const game = await browser.newContext();
  const player = await game.newPage();
  await player.goto("http://localhost:8000/");
  await player.evaluate(() => lobby.score("taprace", 12, { name: "Quiet Otter" })).catch(() => {});
  await signIn(page);
  const before = Number(await page.locator("#figures dd").nth(3).textContent());
  await page.getByRole("link", { name: "Scores" }).click();
  const remove = page.getByRole("button", { name: /Remove Quiet Otter, 12/ }).first();
  await remove.click();
  await page.waitForTimeout(700);
  await remove.click();
  await expect(page.locator("#scores-body tr").filter({ hasText: "Quiet Otter" })).toHaveCount(0);
  await expect.poll(async () => Number(await page.locator("#figures dd").nth(3).textContent())).toBe(before - 1);
  expect(await page.evaluate(() => document.activeElement?.closest("#scores") !== null)).toBe(true);
  await game.close();
});

test("a server that is gone is said in plain words and the old figures are marked", async ({ page }) => {
  await signIn(page);
  await expect(page.locator("#figures dd").first()).toBeVisible();
  await page.route("**/admin/api/status", (route) => route.abort());
  await page.getByRole("link", { name: "Scores" }).click();
  await page.getByRole("link", { name: "Rooms" }).click();
  await expect(page.locator("#rooms-state")).toHaveText("The server cannot be reached");
  await expect(page.locator("#figures")).toHaveAttribute("data-stale", "1");
});

test("a database that cannot be written is said on the page", async ({ page }) => {
  await page.route("**/admin/api/status", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.storage_failing_since = "2026-12-29T10:00:00Z";
    await route.fulfill({ response, json: body });
  });
  await signIn(page);
  await expect(page.locator("#storage")).toBeVisible();
  await expect(page.locator("#storage")).toContainText("cannot be written");
});

test("two quick clicks on Remove do not remove anything", async ({ page, browser }) => {
  const game = await browser.newContext();
  const player = await game.newPage();
  await player.goto("http://localhost:8000/");
  const value = 20 + Math.floor(Math.random() * 79);
  await player.evaluate((value) => lobby.score("taprace", value, { name: "Brave Seal" }), value).catch(() => {});
  await signIn(page);
  await page.getByRole("link", { name: "Scores" }).click();
  const withValue = page.locator("#scores-body tr").filter({ has: page.locator("td.num", { hasText: new RegExp(`^${value}$`) }) });
  await expect(withValue.first()).toBeVisible();
  const before = await withValue.count();
  const remove = withValue.first().getByRole("button");
  await remove.dblclick();
  await expect(remove).toHaveText("Sure?");
  await page.waitForTimeout(300);
  await expect(withValue).toHaveCount(before);
  await game.close();
});
