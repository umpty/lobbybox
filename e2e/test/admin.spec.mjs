import { readFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

const data = process.env.LOBBYBOX_E2E_DATA ?? "/tmp/lobbybox-e2e";
const shots = process.env.LOBBYBOX_E2E_SHOTS ?? "/tmp/lobbybox-e2e-shots";
const admin = "http://127.0.0.1:7878/admin";

const key = () => readFileSync(`${data}/admin.key`, "utf8").trim();

async function signIn(page, value = key()) {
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
  await player.evaluate(() => lobby.score("taprace", 7));
  await signIn(page);
  await expect(page.locator("#rooms-body tr").filter({ hasText: code })).toHaveCount(1);
  await page.getByRole("link", { name: "Scores" }).click();
  const row = page.locator("#scores-body tr").filter({ hasText: "7" }).first();
  await expect(row).toBeVisible();
  const remove = row.getByRole("button");
  await remove.click();
  await expect(remove).toHaveText("Sure?");
  await remove.click();
  await expect(page.locator("#scores-body tr").filter({ hasText: /\b7\b/ })).toHaveCount(0);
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
