import { defineConfig, devices } from '@playwright/test';

const port = Number(process.env.E2E_PORT ?? 5173);

export default defineConfig({
  testDir: './e2e',
  timeout: 60_000,
  // Shared CI runners are slow and noisy: a spec that fails three times in a row is a real failure.
  retries: process.env.CI ? 2 : 0,
  // On CI, an HTML report and a trace of each failure (uploaded by the workflow) say what the
  // page looked like: a flaky step on a loaded runner cannot be reproduced afterwards.
  reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
  use: {
    trace: process.env.CI ? 'retain-on-failure' : 'off',
    baseURL: `http://localhost:${port}`,
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 2,
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'], viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2 } }],
  webServer: {
    command: `pnpm dev --port ${port} --strictPort`,
    url: `http://localhost:${port}`,
    reuseExistingServer: true,
    timeout: 60_000,
  },
});
