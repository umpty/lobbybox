import { defineConfig, devices } from "@playwright/test";

const binary = process.env.LOBBYBOX_BIN ?? "../target/release/lobbybox";
const data = process.env.LOBBYBOX_E2E_DATA ?? "/tmp/lobbybox-e2e";

export default defineConfig({
  testDir: "test",
  workers: 1,
  fullyParallel: false,
  timeout: 60000,
  reporter: [["list"]],
  outputDir: process.env.LOBBYBOX_E2E_OUT ?? "/tmp/lobbybox-e2e-out",
  use: { launchOptions: { args: [] }, trace: "off" },
  webServer: [
    {
      command: `${binary} serve --game taprace --game snake --game duo --origin http://localhost:8000 --rules ../example/rules.toml --data ${data} --listen 127.0.0.1:7878 --joins-per-minute 1000 --rooms-per-address 1000 --scores-per-minute 1000`,
      url: "http://127.0.0.1:7878/healthz",
      reuseExistingServer: false,
      stderr: "pipe",
    },
    { command: "node static.mjs ../example", url: "http://127.0.0.1:8000/", reuseExistingServer: false },
  ],
  projects: [
    { name: "chromium", use: { ...devices["Desktop Chrome"] } },
    { name: "firefox", use: { ...devices["Desktop Firefox"] } },
    { name: "webkit", use: { ...devices["Desktop Safari"] } },
  ],
});
