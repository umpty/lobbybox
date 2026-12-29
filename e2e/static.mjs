import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname, join, normalize, resolve } from "node:path";

const root = resolve(process.argv[2] ?? "example");
const pages = resolve(process.env.LOBBYBOX_E2E_PAGES ?? "/tmp/lobbybox-e2e-pages");
const types = { ".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript" };

createServer(async (request, response) => {
  const path = new URL(request.url ?? "/", "http://localhost").pathname;
  const generated = path.startsWith("/generated/");
  const base = generated ? pages : root;
  const file = normalize(join(base, generated ? path.slice("/generated".length) : path === "/" ? "index.html" : path));
  if (!file.startsWith(base)) {
    response.writeHead(403).end();
    return;
  }
  try {
    const body = await readFile(file);
    response.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream" }).end(body);
  } catch {
    response.writeHead(404).end();
  }
}).listen(8000, "127.0.0.1");
