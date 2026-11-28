/**
 * The Este Mac panel lists every destination (SDD §14.3): a copy to an external drive is visible
 * from the Mac, and each destination opens its detail. A framing that leaves the fourth column out
 * of sight says so and shows it.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page) {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/');
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
}

test('the Este Mac panel lists the destinations and opens each one', async ({ page }) => {
  await open(page);
  await page.locator('.react-flow__node[data-id="mac"] .node-card').click();
  const section = page.getByTestId('mac-destinations');
  await expect(section).toBeVisible();
  const rows = section.getByTestId('mac-destination');
  await expect(rows.first()).toContainText('Este Mac');
  await expect(section).toContainText('Pendrive azul');
  await expect(section).toContainText(/Copia de|Principal de/);
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/24x-mac-panel-destinations.png` });
  await section.getByRole('button', { name: 'Ver el destino Pendrive azul' }).click();
  await expect(page.getByRole('dialog').filter({ hasText: 'Pendrive azul' }).first()).toBeVisible();
});

test('destinations out of view: a hint shows them', async ({ page }) => {
  await open(page);
  await expect(page.getByTestId('destination-node-dest-usb-azul')).toBeVisible();
  await page.waitForTimeout(1200);
  await expect(page.getByTestId('hidden-destinations')).toHaveCount(0);
  // Pan the map far to the right: the fourth column leaves the canvas.
  const pane = page.locator('.react-flow__pane');
  const box = await pane.boundingBox();
  if (!box) throw new Error('pane');
  await page.mouse.move(box.x + 120, box.y + box.height - 160);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width - 40, box.y + box.height - 160, { steps: 12 });
  await page.mouse.up();
  const hint = page.getByTestId('hidden-destinations');
  await expect(hint).toBeVisible();
  await expect(hint).toContainText(/destinos? fuera de la vista/);
  await page.screenshot({ path: `${OUT}/24x-destinations-out-of-view.png` });
  await hint.getByRole('button', { name: 'Mostrar' }).click();
  await expect(hint).toHaveCount(0);
});
