import { mkdirSync, readFileSync, writeFileSync } from "node:fs";

const pages = process.env.LOBBYBOX_E2E_PAGES ?? "/tmp/lobbybox-e2e-pages";

export function publish(name, html) {
  mkdirSync(pages, { recursive: true });
  writeFileSync(`${pages}/${name}`, html);
}

export const blank = "http://localhost:8000/generated/blank.html";

export function publishBlank() {
  publish("blank.html", `<!doctype html><html><body><script src="http://localhost:7878/lobby.js"></script></body></html>`);
}

const opened = new Set();

export async function closeAll() {
  await Promise.all([...opened].map((context) => context.close()));
  opened.clear();
}

export async function useLibrary(target) {
  const other = process.env.LOBBYBOX_E2E_LIB;
  if (other) {
    await target.route("**/lobby.js", (route) => route.fulfill({ contentType: "text/javascript", body: readFileSync(other, "utf8") }));
  }
}

export async function player(browser, game, code) {
  publishBlank();
  const context = await browser.newContext();
  opened.add(context);
  await useLibrary(context);
  const page = await context.newPage();
  await page.goto(blank);
  await page.evaluate(
    async ([game, code]) => {
      window.room = await lobby.join(game, code ? { code } : {});
    },
    [game, code ?? null],
  );
  await listen(page);
  return page;
}

export async function listen(page) {
  await page.evaluate(() => {
    window.got = [];
    window.events = [];
    window.room.on("message", (from, data, meta) => window.got.push({ from, data, seq: meta.seq }));
    for (const name of ["join", "away", "back", "host", "leave", "reconnecting", "reconnected", "problem", "refused", "close"]) {
      try {
        window.room.on(name, (...args) => window.events.push([name, ...args.map((a) => (a && typeof a === "object" ? (a.id ?? a) : a))]));
      } catch {
        continue;
      }
    }
  });
}

export async function resume(page, game) {
  await page.evaluate(async (game) => {
    window.room = await lobby.resume(game);
  }, game);
  await listen(page);
}

export async function pair(browser, game = "snake") {
  const first = await player(browser, game);
  const code = await first.evaluate(() => window.room.code);
  const second = await player(browser, game, code);
  return { first, second, code };
}
