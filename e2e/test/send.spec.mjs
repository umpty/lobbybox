import { expect, test } from "@playwright/test";
import { blank, closeAll, listen, pair, player, publishBlank, resume } from "./helpers.mjs";

test.afterEach(closeAll);

const received = (page, key) => page.evaluate((key) => window.got.map((entry) => entry.data).filter((data) => key in data).map((data) => data[key]), key);

test("a game that moves every frame and shoots twenty times: all twenty shots arrive in order", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(
    () =>
      new Promise((done) => {
        let frame = 0;
        let shots = 0;
        const timer = setInterval(() => {
          window.room.state({ pos: frame });
          if (frame % 10 === 0 && shots < 20) window.room.send({ shot: shots++ });
          frame += 1;
          if (frame === 240) {
            clearInterval(timer);
            done();
          }
        }, 16);
      }),
  );
  await expect.poll(async () => (await received(second, "shot")).length, { timeout: 20000 }).toBe(20);
  expect(await received(second, "shot")).toEqual([...Array(20).keys()]);
  await expect.poll(async () => (await received(second, "pos")).at(-1), { timeout: 10000 }).toBe(239);
  const positions = await received(second, "pos");
  expect(positions.length).toBeLessThan(240);
  expect([...positions].sort((a, b) => a - b)).toEqual(positions);
  expect(await first.evaluate(() => window.room.connected)).toBe(true);
});

test("three messages in one go all arrive, in order", async ({ browser }) => {
  const { first, second } = await pair(browser);
  const answers = await first.evaluate(() => [window.room.send({ move: "e4" }), window.room.send({ clock: 299 }), window.room.send({ turn: "black" })]);
  expect(answers).toEqual([true, true, true]);
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 10000 }).toBe(3);
  expect(await second.evaluate(() => window.got.map((entry) => Object.keys(entry.data)[0]))).toEqual(["move", "clock", "turn"]);
});

test("a board that is changed and sent again arrives as it was when it was sent", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(() => {
    const board = { cells: "..." };
    for (const cells of ["X..", "XX.", "XXX"]) {
      board.cells = cells;
      window.room.send(board);
    }
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 10000 }).toBe(3);
  expect(await second.evaluate(() => window.got.map((entry) => entry.data.cells))).toEqual(["X..", "XX.", "XXX"]);
});

test("260 moves in one go all arrive in order", async ({ browser }) => {
  test.setTimeout(120000);
  const { first, second } = await pair(browser);
  const answers = await first.evaluate(() => Array.from({ length: 260 }, (_, n) => window.room.send({ n })));
  expect(answers.every(Boolean)).toBe(true);
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 60000 }).toBe(260);
  expect(await second.evaluate(() => window.got.map((entry) => entry.data.n))).toEqual([...Array(260).keys()]);
});

test("when the line is full the call says so and the game is told", async ({ browser }) => {
  const { first } = await pair(browser);
  const result = await first.evaluate(() => {
    const answers = Array.from({ length: 600 }, (_, n) => window.room.send({ n }));
    return { accepted: answers.filter(Boolean).length, refused: answers.filter((a) => !a).length, waiting: window.room.waiting, problems: window.events.filter((event) => event[0] === "problem" && event[1] === "queue").length };
  });
  expect(result.accepted).toBe(500);
  expect(result.refused).toBe(100);
  expect(result.problems).toBe(100);
  expect(result.waiting).toBeLessThanOrEqual(500);
});

test("moves sent just before the connection breaks all arrive, once, after it comes back", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(() => {
    for (let n = 0; n < 5; n += 1) window.room.send({ n });
    window.room.socket.close();
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 30000 }).toBe(5);
  await second.waitForTimeout(1500);
  expect(await second.evaluate(() => window.got.map((entry) => entry.data.n))).toEqual([0, 1, 2, 3, 4]);
  expect(await first.evaluate(() => window.events.map((event) => event[0]).filter((name) => name.startsWith("reconn")))).toEqual(["reconnecting", "reconnected"]);
});

test("a turn based game over a connection that breaks in the middle of the game loses no move", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(async () => {
    for (let n = 0; n < 12; n += 1) {
      window.room.send({ move: n });
      if (n === 4 || n === 8) window.room.socket.close();
      await new Promise((resolve) => setTimeout(resolve, 120));
    }
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 40000 }).toBe(12);
  await second.waitForTimeout(1500);
  expect(await second.evaluate(() => window.got.map((entry) => entry.data.move))).toEqual([...Array(12).keys()]);
});

test("a move and a resignation are sent before the player leaves", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(() => {
    window.room.send({ move: "e4" });
    window.room.send({ resign: true });
    window.room.leave();
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 15000 }).toBe(2);
  expect(await second.evaluate(() => window.got.map((entry) => Object.keys(entry.data)[0]))).toEqual(["move", "resign"]);
  await expect.poll(() => second.evaluate(() => window.events.some((event) => event[0] === "leave")), { timeout: 15000 }).toBe(true);
  expect(await first.evaluate(() => window.room.send({ late: 1 }))).toBe(false);
});

test("a position that is sent after a move arrives after it", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(() => {
    window.room.send({ move: "e4" });
    window.room.state({ pos: 1 });
    window.room.state({ pos: 2 });
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 10000 }).toBe(2);
  expect(await second.evaluate(() => window.got.map((entry) => Object.keys(entry.data)[0]))).toEqual(["move", "pos"]);
  expect(await second.evaluate(() => window.got[1].data.pos)).toBe(2);
  expect(await second.evaluate(() => window.got.length)).toBe(2);
});

test("the library knows the number of the last message that came", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(() => {
    window.room.send({ a: 1 });
    window.room.send({ a: 2 });
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 10000 }).toBe(2);
  expect(await second.evaluate(() => [window.room.lastSeq, window.got.at(-1).seq])).toEqual(await second.evaluate(() => [window.got.at(-1).seq, window.got.at(-1).seq]));
  expect(await second.evaluate(() => window.room.lastSeq)).toBeGreaterThan(0);
});

test("a guest who reloads gets the place back at once, also in a room of two", async ({ browser }) => {
  const { first, second, code } = await pair(browser, "duo");
  const before = await second.evaluate(() => window.room.you);
  await second.reload();
  const back = await second.evaluate(async () => {
    const room = await lobby.resume("duo");
    return room === null ? null : { you: room.you, code: room.code, players: room.players.length };
  });
  expect(back).toEqual({ you: before, code, players: 2 });
  await expect.poll(() => first.evaluate(() => window.events.map((event) => event[0]).join()), { timeout: 10000 }).toBe("join,away,back");
});

test("the maker of a room who reloads is host again and the friend stays in the same room", async ({ browser }) => {
  const { first, second, code } = await pair(browser, "duo");
  const maker = await first.evaluate(() => window.room.you);
  await first.reload();
  const back = await first.evaluate(async () => {
    const room = await lobby.resume("duo");
    return { you: room.you, host: room.host, code: room.code, isHost: room.isHost };
  });
  expect(back).toEqual({ you: maker, host: maker, code, isHost: true });
  await expect.poll(() => second.evaluate(() => window.events.filter((event) => event[0] === "host").map((event) => event[1]).join()), { timeout: 10000 }).toBe(`${await second.evaluate(() => window.room.you)},${maker}`);
  expect(await second.evaluate(() => window.room.code)).toBe(code);
});

test("joining with the code of the place that the tab holds takes the place back", async ({ browser }) => {
  const { second, code } = await pair(browser, "duo");
  const before = await second.evaluate(() => window.room.you);
  await second.reload();
  const you = await second.evaluate(async (code) => (await lobby.join("duo", { code })).you, code);
  expect(you).toBe(before);
});

test("a tab with nothing to take back resumes nothing", async ({ browser }) => {
  publishBlank();
  const context = await browser.newContext();
  const page = await context.newPage();
  await page.goto(blank);
  expect(await page.evaluate(() => lobby.resume("snake"))).toBeNull();
  await context.close();
});

test("a place whose room is gone is forgotten", async ({ browser }) => {
  const first = await player(browser, "snake");
  await first.evaluate(() => window.room.leave());
  await first.reload();
  expect(await first.evaluate(() => lobby.resume("snake"))).toBeNull();
});

const numbers = (page) => page.evaluate(() => window.got.map((entry) => entry.data.n));

test("after a reload the messages go on: what was sent before and after all arrives, once", async ({ browser }) => {
  const { first, second } = await pair(browser, "duo");
  await second.evaluate(() => {
    for (let n = 0; n < 10; n += 1) window.room.send({ n });
  });
  await expect.poll(() => first.evaluate(() => window.got.length), { timeout: 15000 }).toBe(10);
  await second.reload();
  await resume(second, "duo");
  const answers = await second.evaluate(() => Array.from({ length: 15 }, (_, n) => window.room.send({ n: n + 10 })));
  expect(answers.every(Boolean)).toBe(true);
  await expect.poll(() => first.evaluate(() => window.got.length), { timeout: 15000 }).toBe(25);
  expect(await numbers(first)).toEqual([...Array(25).keys()]);
  await expect.poll(() => second.evaluate(() => window.room.waiting), { timeout: 10000 }).toBe(0);
});

test("what still waits in the line at a reload is sent afterwards", async ({ browser }) => {
  const { first, second } = await pair(browser, "duo");
  await first.evaluate(() => {
    for (let n = 0; n < 40; n += 1) window.room.send({ n });
  });
  await first.reload();
  await resume(first, "duo");
  await first.evaluate(() => {
    for (let n = 40; n < 46; n += 1) window.room.send({ n });
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 30000 }).toBe(46);
  await second.waitForTimeout(1000);
  expect(await numbers(second)).toEqual([...Array(46).keys()]);
});

test("a refused message is reported with its reason and the ones after it go on", async ({ browser }) => {
  const { first, second } = await pair(browser);
  await first.evaluate(() => {
    window.room.send({ chat: "see www.example.org" });
    for (let n = 0; n < 4; n += 1) window.room.send({ n });
  });
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 15000 }).toBe(4);
  expect(await numbers(second)).toEqual([0, 1, 2, 3]);
  const told = await first.evaluate(() => window.events.filter((event) => event[0] === "refused"));
  expect(told).toEqual([["refused", { chat: "see www.example.org" }, "link", "links are not passed on"]]);
  await first.waitForTimeout(3000);
  const events = await first.evaluate(() => window.events.map((event) => event[0]));
  expect(events.filter((name) => name === "reconnecting")).toEqual([]);
  expect(await first.evaluate(() => window.room.waiting)).toBe(0);
});

test("a message that is too long is refused by send and the next one goes on", async ({ browser }) => {
  const { first, second } = await pair(browser);
  const answers = await first.evaluate(() => [window.room.send({ big: "x".repeat(17000) }), window.room.send({ n: 1 })]);
  expect(answers).toEqual([false, true]);
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 10000 }).toBe(1);
  expect(await first.evaluate(() => window.events.filter((event) => event[0] === "problem").map((event) => event[1]))).toEqual(["too_big"]);
  expect(await first.evaluate(() => window.events.some((event) => event[0] === "reconnecting"))).toBe(false);
});

test("a receiver that does not exist does not hold up the line", async ({ browser }) => {
  const { first, second } = await pair(browser);
  const answers = await first.evaluate(() => [window.room.send({ a: 1 }, "bob"), window.room.send({ a: 2 }, -1), window.room.send({ a: 3 }, 77), window.room.send({ n: 4 })]);
  expect(answers).toEqual([false, false, true, true]);
  await expect.poll(() => second.evaluate(() => window.got.length), { timeout: 10000 }).toBe(1);
  await expect.poll(() => first.evaluate(() => window.events.filter((event) => event[0] === "refused").map((event) => event[2]).join()), { timeout: 10000 }).toBe("no_player");
});

test("a copied tab takes the place and the older one is told and stays quiet", async ({ browser }) => {
  const { first, second } = await pair(browser, "duo");
  const opened = second.waitForEvent("popup");
  await second.evaluate(() => {
    window.open(location.href);
  });
  const copy = await opened;
  await copy.waitForLoadState();
  await resume(copy, "duo");
  await expect.poll(() => second.evaluate(() => window.events.filter((event) => event[0] === "close").map((event) => event[1]).join()), { timeout: 10000 }).toBe("elsewhere");
  await first.waitForTimeout(4000);
  expect(await first.evaluate(() => window.events.filter((event) => event[0] === "back").length)).toBeLessThanOrEqual(1);
  expect(await second.evaluate(() => [window.room.connected, window.room.send({ late: 1 })])).toEqual([false, false]);
  expect(await copy.evaluate(() => [window.room.connected, window.room.send({ n: 1 })])).toEqual([true, true]);
  await expect.poll(() => first.evaluate(() => window.got.length), { timeout: 10000 }).toBe(1);
});
