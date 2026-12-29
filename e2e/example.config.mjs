import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { defineConfig, devices } from "@playwright/test";

const root = resolve(import.meta.dirname, "..");
const readme = readFileSync(`${root}/README.md`, "utf8");

function command(start, part) {
  const found = readme.split("`").find((text) => text.startsWith(start) && text.includes(part));
  if (!found) throw new Error(`the README has no command that starts with ${start}`);
  return found;
}

const binary = resolve(process.env.LOBBYBOX_BIN ?? `${root}/target/release/lobbybox`);
const data = process.env.LOBBYBOX_E2E_DATA ?? "/tmp/lobbybox-e2e-example";
const server = command("lobbybox serve", "--rules example/rules.toml").replace(/^lobbybox/, binary);

export default defineConfig({
  testDir: "example",
  workers: 1,
  fullyParallel: false,
  timeout: 60000,
  reporter: [["list"]],
  outputDir: process.env.LOBBYBOX_E2E_OUT ?? "/tmp/lobbybox-e2e-out",
  webServer: [
    {
      command: server,
      cwd: root,
      env: { LOBBYBOX_DATA: data },
      url: "http://127.0.0.1:7878/healthz",
      reuseExistingServer: false,
      stderr: "pipe",
    },
    {
      command: command("python3 -m http.server", "--directory example"),
      cwd: root,
      url: "http://127.0.0.1:8000/",
      reuseExistingServer: false,
    },
  ],
  projects: [
    { name: "chromium", use: { ...devices["Desktop Chrome"] } },
    { name: "firefox", use: { ...devices["Desktop Firefox"] } },
    { name: "webkit", use: { ...devices["Desktop Safari"] } },
  ],
});
