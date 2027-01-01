import { expect, test } from "@playwright/test";

const GAME = "http://localhost:8000/?seconds=8";

async function open(browser) {
  const context = await browser.newContext({ locale: "en-US" });
  const page = await context.newPage();
  await page.goto(GAME);
  return page;
}

async function pair(browser) {
  const first = await open(browser);
  await first.getByRole("button", { name: "Create room" }).click();
  await expect(first.locator("#room-code")).toHaveText(/^[BCDFGHJKMPRSTXZ]{4}$/);
  const code = (await first.locator("#room-code").textContent()) ?? "";
  const second = await open(browser);
  await second.getByLabel("Code").fill(code.toLowerCase());
  await second.getByRole("button", { name: "Join" }).click();
  await expect(second.locator("#room-code")).toHaveText(code);
  await expect(first.locator("#players li")).toHaveCount(2);
  await expect(second.locator("#players li")).toHaveCount(2);
  return { first, second, code };
}

const taps = { chromium: [5, 3], firefox: [9, 7], webkit: [13, 11] };

test("two players join by code, race and see the scores", async ({ browser, browserName }) => {
  // All engines share one server and names repeat, so each one scores above the one before.
  const [more, fewer] = taps[browserName];
  const { first, second } = await pair(browser);
  await expect(first.locator("#begin")).toBeVisible();
  await expect(second.locator("#begin")).toBeHidden();
  await first.getByRole("button", { name: "Start" }).click();
  await expect(first.locator("#tap")).toBeEnabled();
  await expect(second.locator("#tap")).toBeEnabled();
  for (let tap = 0; tap < more; tap += 1) await first.locator("#tap").click();
  for (let tap = 0; tap < fewer; tap += 1) await second.locator("#tap").click();
  await expect(second.locator("#players li").first().locator("b")).toHaveText(`${more}`);
  await expect(first.locator("#clock")).toHaveText(`${more} taps`, { timeout: 10000 });
  await expect(second.locator("#clock")).toHaveText(`${fewer} taps`, { timeout: 10000 });
  const names = [await first.evaluate(() => window.room.name), await second.evaluate(() => window.room.name)];
  await expect
    .poll(async () => {
      const top = await first.evaluate(() => lobby.top("taprace", { days: 7, limit: 100 }));
      return names.map((name) => top.scores.find((entry) => entry.name === name)?.value);
    }, { timeout: 10000 })
    .toEqual([more, fewer]);
  await first.context().close();
  await second.context().close();
});

test("a player whose connection drops comes back to the same place", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(() => {
    window.seen = [];
    for (const event of ["away", "back"]) window.room.on(event, () => window.seen.push(event));
  });
  const before = await second.evaluate(() => ({ you: window.room.you, name: window.room.name }));
  await second.evaluate(() => window.room.socket.close());
  await expect.poll(() => first.evaluate(() => window.seen.join()), { timeout: 15000 }).toBe("away,back");
  const after = await second.evaluate(() => ({ you: window.room.you, name: window.room.name, connected: window.room.connected }));
  expect(after).toEqual({ ...before, connected: true });
  await first.context().close();
  await second.context().close();
});

test("the host role passes on when the host page goes away", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.context().close();
  await expect(second.locator("#players li").filter({ hasText: "(you), host" })).toHaveCount(1, { timeout: 10000 });
  await expect(second.locator("#begin")).toBeVisible();
  await second.context().close();
});

test("a wrong code is told in a few words", async ({ browser }) => {
  const page = await open(browser);
  await page.getByLabel("Code").fill("BCDF");
  await page.getByRole("button", { name: "Join" }).click();
  await expect(page.getByRole("alert")).toHaveText("no such room");
  await page.context().close();
});
