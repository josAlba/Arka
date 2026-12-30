/**
 * "Reparar" (SDD §10.8): a copy lost in Este Mac is stored again from the pen drive, and a
 * version with no sound copy left says so and offers a full copy or going on without it.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page, hash: string) {
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(`/${hash}`);
}

/** The task whose latest version is damaged in the story of the mock. */
async function openDamagedTask(page: Page) {
  await open(page, '#/tasks');
  await page.getByTestId('task-row').filter({ hasText: 'nas-media' }).first().click();
  await expect(page.getByTestId('task-detail')).toBeVisible();
}

test('a copy missing in one destination is stored again from the other', async ({ page }) => {
  await open(page, '#/tasks');
  const planId = await page.getByTestId('task-row').filter({ hasText: 'shop' }).first().getAttribute('data-plan');
  const versionId = await page.evaluate((plan) => {
    const seam = (window as unknown as { __arkaMockCrypto: { loseDeliveredFromThisMac: (p: string) => string | null } }).__arkaMockCrypto;
    return seam.loseDeliveredFromThisMac(plan ?? '');
  }, planId);
  expect(versionId).not.toBeNull();
  // The registry filtered by the task: the row is not virtualized away.
  await page.evaluate((plan) => (location.hash = `#/tasks/${plan}`), planId);
  await page.getByRole('button', { name: 'Ver todas en el Registro' }).click();
  const row = page.locator(`[data-version="${versionId}"]`);
  await expect(row).toBeVisible();
  await row.click();
  const item = page.locator(`[data-version-item="${versionId}"]`);
  await expect(item.locator('[data-copy-state="missing"]').first()).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/34x-registry-repair.png` });
  await item.getByRole('button', { name: 'Reparar' }).click();
  await expect(page.getByText('Guardándola otra vez en Este Mac')).toBeVisible();
  await expect(item.locator('[data-copy-state="missing"]')).toHaveCount(0);
  await expect(item.getByRole('button', { name: 'Reparar' })).toHaveCount(0);
});

test('a version with no sound copy left offers a full copy or going on without it', async ({ page }) => {
  await openDamagedTask(page);
  const versions = page.getByTestId('task-versions');
  await versions.scrollIntoViewIfNeeded();
  const repair = versions.getByRole('listitem').getByRole('button', { name: 'Reparar' }).first();
  await expect(repair).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/34x-task-repair.png` });

  // Cancel changes nothing.
  await repair.click();
  const dialog = page.getByRole('dialog', { name: 'Esta copia no se puede reparar' });
  await expect(dialog).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/34x-lost-version.png` });
  await dialog.getByRole('button', { name: 'Cancelar' }).click();
  await expect(dialog).toHaveCount(0);

  // A full copy starts; the damaged file stays until the user drops it.
  await repair.click();
  await dialog.getByRole('button', { name: 'Hacer copia completa' }).click();
  await expect(page.getByText(/Copia completa de .+ en marcha/)).toBeVisible();
  await expect(repair).toBeVisible();

  // Going on without it: nothing left to repair.
  await repair.click();
  await dialog.getByRole('button', { name: 'Continuar sin ella' }).click();
  await expect(page.getByText(/queda en el registro como eliminada/)).toBeVisible();
  await expect(versions.getByRole('button', { name: 'Reparar' })).toHaveCount(0);
});
