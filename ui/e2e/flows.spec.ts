/** Main flows of the schematic against the mock backend. */
import { expect, test } from '@playwright/test';

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.clear();
  });
});

test('copy now from the side panel shows the run in the dock and cancels it', async ({ page }) => {
  await page.goto('/');
  await page.locator('.react-flow__node[data-id="r:plan-www"]').click();
  const panel = page.getByRole('complementary', { name: '/var/www' });
  await panel.getByRole('button', { name: 'Copiar ahora' }).click();
  const dock = page.getByRole('region', { name: 'Copias en curso' });
  await expect(dock.getByText('/var/www')).toBeVisible();
  await panel.getByRole('button', { name: 'Cancelar copia' }).click();
  await expect(dock.getByText('/var/www')).toHaveCount(0, { timeout: 5_000 });
});

test('keyboard: Tab reaches a node and Enter opens its panel', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  await page.locator('.react-flow__node[data-id="s:srv-api-02"]').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('complementary', { name: 'api_prod' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('complementary', { name: 'api_prod' })).toHaveCount(0);
});

test('stress mode keeps the frame budget', async ({ page }) => {
  await page.goto('/?stress=1');
  // Building 30 servers on a cold, shared runner can take far longer than the default 5 s.
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible({ timeout: 30_000 });
  await page.waitForTimeout(3000);
  const frames = await page.evaluate(
    () =>
      new Promise<number[]>((resolve) => {
        const out: number[] = [];
        let last = performance.now();
        const tick = (now: number) => {
          out.push(now - last);
          last = now;
          if (out.length < 180) requestAnimationFrame(tick);
          else resolve(out);
        };
        requestAnimationFrame(tick);
      }),
  );
  const sorted = [...frames].sort((a, b) => a - b);
  const p95 = sorted[Math.floor(sorted.length * 0.95)] ?? 0;
  const avg = frames.reduce((s, f) => s + f, 0) / frames.length;
  console.log(`stress frames: avg ${avg.toFixed(1)} ms · p95 ${p95.toFixed(1)} ms`);
  // Headless machines are slower than a Mac: the budget here is generous; the 16 ms target
  // is checked on the desktop with the performance panel. A shared CI runner has no GPU and
  // noisy neighbours, so there the frame time measures the runner, not the schematic: the
  // check only proves the page keeps animating (a hang or a render loop goes far past it).
  const budget = process.env.CI ? 100 : 25;
  expect(avg).toBeLessThan(budget);
});
