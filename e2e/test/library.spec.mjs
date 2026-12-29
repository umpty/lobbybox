import { expect, test } from "@playwright/test";
import { blank, publishBlank, useLibrary } from "./helpers.mjs";

function scripted() {
  window.sockets = [];
  window.WebSocket = class extends EventTarget {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSED = 3;
    readyState = 0;
    sent = [];
    constructor() {
      super();
      window.sockets.push(this);
    }
    send(text) {
      this.sent.push(JSON.parse(text));
    }
    close() {
      this.drop();
    }
    drop() {
      if (this.readyState === 3) return;
      this.readyState = 3;
      this.dispatchEvent(new Event("close"));
    }
    say(message) {
      this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(message) }));
    }
    welcome(lastN = 0) {
      this.readyState = 1;
      this.dispatchEvent(new Event("open"));
      this.say({ t: "joined", code: "BCDF", game: "snake", you: 1, name: "Calm Fox", secret: "s".repeat(48), host: 1, public: false, hold: 60, sleep: 1800, last_n: lastN, max: 16384, back: lastN > 0, players: [{ id: 1, name: "Calm Fox", here: true }] });
    }
  };
}

async function connected(page) {
  publishBlank();
  await useLibrary(page);
  await page.addInitScript(scripted);
  await page.clock.install();
  await page.goto(blank);
  await page.evaluate(() => {
    window.events = [];
    window.pending = lobby.join("snake").then((room) => {
      window.room = room;
      room.on("refused", (data, type) => window.events.push(["refused", data, type]));
      room.on("close", (reason) => window.events.push(["close", reason]));
    });
    window.sockets[0].welcome();
  });
  await page.evaluate(() => window.pending);
}

const sends = (page, socket) => page.evaluate((socket) => window.sockets[socket].sent.filter((message) => message.t === "send").map((message) => message.n), socket);

test("after a break what was not confirmed goes out again at once", async ({ page }) => {
  await connected(page);
  await page.evaluate(() => ["a", "b", "c"].forEach((data) => window.room.send(data)));
  await page.clock.runFor(200);
  await page.evaluate(() => {
    window.sockets[0].say({ t: "ack", n: 1 });
    window.sockets[0].drop();
  });
  await page.evaluate(() => window.sockets[1].welcome(1));
  await page.clock.runFor(200);
  expect(await sends(page, 1)).toEqual([2, 3]);
});

test("a message that nobody confirms is sent again", async ({ page }) => {
  await connected(page);
  await page.evaluate(() => window.room.send("a"));
  await page.clock.runFor(2000);
  expect(await sends(page, 0)).toEqual([1]);
  await page.clock.runFor(1000);
  expect(await sends(page, 0)).toEqual([1, 1]);
});

test("a message that the server was too busy for is sent again soon", async ({ page }) => {
  await connected(page);
  await page.evaluate(() => window.room.send("a"));
  await page.clock.runFor(100);
  await page.evaluate(() => window.sockets[0].say({ t: "error", type: "busy", message: "the room is busy" }));
  await page.clock.runFor(600);
  expect(await sends(page, 0)).toEqual([1, 1]);
});

test("what is confirmed is not sent again and does not wait", async ({ page }) => {
  await connected(page);
  await page.evaluate(() => ["a", "b"].forEach((data) => window.room.send(data)));
  await page.clock.runFor(200);
  await page.evaluate(() => window.sockets[0].say({ t: "ack", n: 2 }));
  await page.clock.runFor(8000);
  expect(await sends(page, 0)).toEqual([1, 2]);
  expect(await page.evaluate(() => window.room.waiting)).toBe(0);
});

test("leaving forgets the place", async ({ page }) => {
  await connected(page);
  expect(await page.evaluate(() => sessionStorage.length)).toBe(1);
  await page.evaluate(() => window.room.leave());
  await page.clock.runFor(100);
  expect(await page.evaluate(() => sessionStorage.length)).toBe(0);
});

test("a replaced connection ends the room and nothing tries again", async ({ page }) => {
  await connected(page);
  await page.evaluate(() => {
    window.sockets[0].say({ t: "replaced" });
    window.sockets[0].drop();
  });
  await page.clock.runFor(120000);
  expect(await page.evaluate(() => [window.sockets.length, window.events, sessionStorage.length])).toEqual([1, [["close", "elsewhere"]], 0]);
});

test("a refusal takes the message out of the line", async ({ page }) => {
  await connected(page);
  await page.evaluate(() => [{ x: 1 }, { x: 2 }].forEach((data) => window.room.send(data)));
  await page.clock.runFor(200);
  await page.evaluate(() => window.sockets[0].say({ t: "refused", n: 1, type: "link", message: "links are not passed on" }));
  await page.clock.runFor(8000);
  expect(await page.evaluate(() => window.events)).toEqual([["refused", { x: 1 }, "link"]]);
  const sent = await sends(page, 0);
  expect(sent.slice(0, 2)).toEqual([1, 2]);
  expect([...new Set(sent.slice(2))]).toEqual([2]);
});

test("a room that is away is tried for as long as it sleeps", async ({ page }) => {
  await connected(page);
  await page.evaluate(() => window.sockets[0].drop());
  for (let minute = 0; minute < 10; minute += 1) {
    await page.clock.runFor(60000);
    await page.evaluate(() => window.sockets.at(-1).drop());
  }
  expect(await page.evaluate(() => window.events)).toEqual([]);
});
