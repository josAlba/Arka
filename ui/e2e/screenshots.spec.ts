/**
 * Visual verification of the schematic against the mock backend. Writes the
 * reference captures to docs/ui/screenshots/ (AGENTS.md §6.4, PRs with UI).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

async function open(page: Page, url = '/', theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript((t) => {
    localStorage.setItem('arka.theme', t);
    localStorage.removeItem('arka.schematic.positions');
    localStorage.removeItem('arka.schematic.collapsed');
  }, theme);
  await page.goto(url);
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  // Let the entrance (spring + draw) settle and the live copy move.
  await page.waitForTimeout(3500);
}

test('schematic · dark · copy in progress', async ({ page }) => {
  await open(page);
  await expect(page.getByRole('region', { name: 'Copias en curso' })).toBeVisible();
  await page.screenshot({ path: `${OUT}/01-schematic-dark-copying.png` });
});

test('schematic · light · copy in progress', async ({ page }) => {
  await open(page, '/', 'light');
  await page.screenshot({ path: `${OUT}/02-schematic-light-copying.png` });
});

test('schematic · server collapsed', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Plegar recursos de web-01' }).click();
  await page.waitForTimeout(1400);
  await expect(page.locator('.react-flow__node[data-id="r:plan-shop"]')).toHaveCount(0);
  await page.screenshot({ path: `${OUT}/03-schematic-server-collapsed.png` });
});

test('schematic · side panel', async ({ page }) => {
  await open(page);
  await page.locator('.react-flow__node[data-id="r:plan-shop"]').click();
  await expect(page.getByRole('complementary', { name: 'shop' })).toBeVisible();
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/04-schematic-side-panel.png` });
});

test('schematic · Mac summary', async ({ page }) => {
  await open(page);
  await page.locator('.react-flow__node[data-id="mac"]').click();
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/05-schematic-mac-panel.png` });
});

test('schematic · stress (30 servers, 60 resources, 5 copies)', async ({ page }) => {
  await open(page, '/?stress=1');
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/06-schematic-stress.png` });
  // Zoom toward the Mac: the semantic zoom switches back to full cards.
  const mac = await page.locator('.react-flow__node[data-id="mac"]').boundingBox();
  if (mac) {
    await page.mouse.move(mac.x - 120, mac.y + mac.height / 2);
    for (let i = 0; i < 8; i++) {
      await page.keyboard.down('Control');
      await page.mouse.wheel(0, -120);
      await page.keyboard.up('Control');
      await page.waitForTimeout(60);
    }
  }
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/06b-schematic-stress-zoomed.png` });
});

test('schematic · reduced motion', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('arka.motion', 'reduced'));
  await open(page);
  await page.screenshot({ path: `${OUT}/07-schematic-reduced-motion.png` });
});

test('schematic · empty state', async ({ page }) => {
  await open(page, '/?empty=1');
  await page.screenshot({ path: `${OUT}/08-schematic-empty.png` });
});

test('command palette', async ({ page }) => {
  await open(page);
  await page.keyboard.press('ControlOrMeta+k');
  await page.keyboard.type('web');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/09-command-palette.png` });
});
