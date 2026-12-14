import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "e2e", testMatch: /demo-claxbot-buy\.spec\.ts$/, workers: 1, timeout: 120_000, expect: { timeout: 60_000 },
  outputDir: process.env.DEMO_OUT + "/run-tmp",
  use: { browserName: "chromium", viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2,
    launchOptions: { executablePath: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" } },
});
