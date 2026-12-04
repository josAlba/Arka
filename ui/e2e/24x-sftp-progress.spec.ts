/** Overall completion stays stable when the estimate of byte work changes between phases. */
import { expect, test } from '@playwright/test';

test('overall progress uses backend completion, including with reduced motion', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.motion', 'reduced');
  });
  // Install before the app creates intervals; installing later leaves native timers alive.
  await page.clock.install();
  await page.goto('/');
  await expect(page.locator('.react-flow__node[data-id="r:plan-shop"]')).toBeVisible();
  await page.locator('.react-flow__node[data-id="r:plan-shop"]').click();
  const panel = page.getByRole('complementary', { name: 'shop' });
  await expect(panel).toBeVisible();
  // Stop the simulated backend clock, not the real IPC implementation under test in Rust.
  await page.clock.pauseAt(new Date(Date.now() + 1000));
  await page.evaluate(async () => {
    const path = '/src/lib/live-store.ts';
    const { useLiveStore } = await import(/* @vite-ignore */ path);
    const store = useLiveStore.getState();
    const sample = store.progressByPlan['plan-shop'];
    if (!sample) throw new Error('expected a live mock copy');
    store.applyProgress([{ ...sample, completion: 6000, bytesDone: 100, bytesTotal: 100 }]);
  });
  await page.clock.runFor(1);
  await expect(panel.getByText('60 %', { exact: true })).toBeVisible();
  await page.evaluate(async () => {
    const path = '/src/lib/live-store.ts';
    const { useLiveStore } = await import(/* @vite-ignore */ path);
    const store = useLiveStore.getState();
    const sample = store.progressByPlan['plan-shop'];
    store.applyProgress([{ ...sample, completion: 6000, phase: 'verifying', bytesDone: 100, bytesTotal: 400 }]);
  });
  await page.clock.runFor(1);
  await expect(panel.getByText('60 %', { exact: true })).toBeVisible();
  await page.screenshot({ path: '../docs/ui/screenshots/24x-sftp-stable-progress.png' });
});
