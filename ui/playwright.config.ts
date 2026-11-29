import { defineConfig, devices } from '@playwright/test';

// The specs run against the production bundle (`vite build` + `vite preview`), the one the
// Tauri window loads: one chunk and React in production mode. In the dev server every fresh
// browser context fetched ~650 untransformed modules and ran React's development build, so on
// a shared CI runner the first paint of the schematic took 4–6 s, right at the edge of the
// 5 s `expect` timeout (SDD §18). `E2E_SERVER=dev` runs them against the dev server instead
// (HMR while writing a spec; it reuses one that is already running on that port).
const dev = process.env.E2E_SERVER === 'dev';
const port = Number(process.env.E2E_PORT ?? (dev ? 5173 : 4173));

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
  webServer: dev
    ? {
        command: `pnpm dev --port ${port} --strictPort`,
        url: `http://localhost:${port}`,
        reuseExistingServer: true,
        timeout: 60_000,
      }
    : {
        // Always a fresh build: a preview left running would serve yesterday's code.
        command: `pnpm exec vite build --outDir dist-e2e --emptyOutDir && pnpm exec vite preview --outDir dist-e2e --port ${port} --strictPort`,
        url: `http://localhost:${port}`,
        reuseExistingServer: false,
        timeout: 180_000,
      },
});
