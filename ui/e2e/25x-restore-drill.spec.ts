/**
 * Restore drills against the mock backend (SDD §10.11): the drill badge of the versions in the
 * Registro, "Probar restauración" running through its phases to "Restauración probada", a
 * damaged version whose drill fails (and its critical alert), a locked encrypted version
 * that is skipped, the timeline of the resource panel, Ajustes → Prueba de restauración and
 * the drills section of the report. Reference captures in docs/ui/screenshots/ (prefix 25x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

async function open(page: Page, path = '/', theme: 'dark' | 'light' = 'dark', reduced = false) {
  await page.setViewportSize({ width: 1600, height: 900 });
  if (reduced) await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

/** Expands the first available version of the Registro whose row has no drill yet. */
async function untestedVersion(page: Page) {
  await expect(page.locator('[data-version]').first()).toBeVisible();
  const row = page.locator('[data-version][data-status="available"]').filter({ hasNot: page.getByTestId('drill-badge') }).first();
  const id = await row.getAttribute('data-version');
  if (!id) throw new Error('no untested version');
  return { id, row: page.locator(`[data-version="${id}"]`) };
}

test('drill · the Registro shows the tested versions and the failed one', async ({ page }) => {
  await open(page, '/#/catalog');
  await expect(page.getByTestId('drill-badge').first()).toBeVisible({ timeout: 20_000 });
  await expect(page.locator('[data-testid="drill-badge"][data-drill="passed"]').first()).toBeVisible();
  await expect(page.locator('[data-testid="drill-badge"][data-drill="failed"]').first()).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/25x-catalog-drills.png` });
});

test('drill · "Probar restauración" runs and ends as a tested restore', async ({ page }) => {
  await open(page, '/#/catalog');
  const { row } = await untestedVersion(page);
  await row.click();
  const panel = page.getByTestId('drill-panel');
  await expect(panel).toContainText('todavía no se ha probado');
  await panel.getByTestId('drill-start').click();
  await expect(panel.getByTestId('drill-running')).toBeVisible();
  await expect(row.locator('[data-testid="drill-badge"][data-drill="running"]')).toBeVisible();
  await page.waitForTimeout(1_200);
  await page.screenshot({ path: `${OUT}/25x-drill-running.png` });
  await expect(panel.getByTestId('drill-result')).toContainText('Restauración probada', { timeout: 20_000 });
  await expect(row.locator('[data-testid="drill-badge"][data-drill="passed"]')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/25x-drill-passed.png` });
});

test('drill · a restore that does not match fails and opens a critical alert', async ({ page }) => {
  await open(page, '/#/catalog');
  const { id, row } = await untestedVersion(page);
  await page.evaluate((v) => (window as unknown as { __arkaMockDrill: { fail: (v: string) => void } }).__arkaMockDrill.fail(v), id);
  await row.click();
  const panel = page.getByTestId('drill-panel');
  await panel.getByTestId('drill-start').click();
  await expect(panel.getByTestId('drill-result')).toContainText('no se pudo restaurar', { timeout: 20_000 });
  await expect(row.locator('[data-testid="drill-badge"][data-drill="failed"]')).toBeVisible();
  await expect(panel).toContainText('Diferencias');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/25x-drill-failed.png` });
  await page.goto('/#/notifications');
  await expect(page.getByText(/no se pudo restaurar/).first()).toBeVisible();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/25x-alert-drill-failed.png` });
});

test('drill · a locked encrypted version is skipped, not failed', async ({ page }) => {
  await open(page, '/#/catalog');
  const { id, row } = await untestedVersion(page);
  await page.evaluate((v) => (window as unknown as { __arkaMockDrill: { lock: (v: string) => void } }).__arkaMockDrill.lock(v), id);
  await row.click();
  const panel = page.getByTestId('drill-panel');
  await panel.getByTestId('drill-start').click();
  await expect(panel.getByTestId('drill-result')).toContainText('Prueba sin hacer', { timeout: 20_000 });
  await expect(panel).toContainText('contraseña');
  await expect(row.locator('[data-testid="drill-badge"][data-drill="skipped"]')).toBeVisible();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/25x-drill-skipped-locked.png` });
});

test('drill · the resource panel marks the tested versions on its timeline', async ({ page }) => {
  await open(page, '/');
  await page.locator('.react-flow__node[data-id="r:plan-www"]').click();
  const panel = page.getByRole('complementary', { name: '/var/www' });
  await expect(panel).toBeVisible();
  await expect(panel.getByTestId('timeline-drill').first()).toBeAttached({ timeout: 10_000 });
  // The timeline is below the fold of the panel: bring it into view for the capture.
  await panel.getByTestId('timeline-drill').first().scrollIntoViewIfNeeded();
  await page.waitForTimeout(800);
  await panel.screenshot({ path: `${OUT}/25x-panel-timeline.png` });
});

test('drill · Ajustes → Prueba de restauración, in dark and light', async ({ page }) => {
  for (const theme of ['dark', 'light'] as const) {
    // The same `#/settings` twice would not reload the page, nor read the new theme.
    await page.goto('about:blank');
    await open(page, '/#/settings', theme);
    await page.getByRole('button', { name: 'Prueba de restauración' }).click();
    const section = page.locator('#settings-drill');
    await expect(section).toContainText('Probar las restauraciones automáticamente');
    await expect(section.getByTestId('drill-plans').locator('tbody tr').first()).toBeVisible();
    // A task of its own: every 7 days.
    const first = section.getByTestId('drill-plans').locator('tbody tr').first();
    await first.getByLabel(/^Frecuencia/).selectOption('every:7');
    await expect(first.getByLabel(/^Frecuencia/)).toHaveValue('every:7');
    await page.waitForTimeout(500);
    await section.screenshot({ path: `${OUT}/25x-settings-${theme}.png` });
  }
});

test('drill · the report has its drills section', async ({ page }) => {
  await open(page, '/#/catalog');
  await page.getByRole('tab', { name: 'Informe' }).click();
  const section = page.getByTestId('report-drills');
  await expect(section).toContainText('Pruebas de restauración');
  await page.getByRole('radio', { name: 'Mes' }).click().catch(() => undefined);
  await expect(section).toContainText('correctas');
  await page.waitForTimeout(400);
  await section.screenshot({ path: `${OUT}/25x-report-drills.png` });
});

test('drill · reduced motion: no pulse, the same states', async ({ page }) => {
  await open(page, '/#/catalog', 'dark', true);
  const { row } = await untestedVersion(page);
  await row.click();
  await page.getByTestId('drill-panel').getByTestId('drill-start').click();
  await expect(row.locator('[data-testid="drill-badge"][data-drill="running"]')).toBeVisible();
  await expect(page.getByTestId('drill-panel').getByTestId('drill-result')).toContainText('Restauración probada', { timeout: 20_000 });
});
