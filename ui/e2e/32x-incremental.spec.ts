/**
 * Incremental copies (ADR-013, SDD §14.4, issue #39) against the mock backend: the task wizard
 * offers the backup mode of a files task (zip by default, the incremental one recommended for a
 * large source but never selected by itself) and creates an incremental task; the Tasks list,
 * the schematic and the Registro mark the incremental tasks and versions; the report of a
 * version shows its deduplication; the destination shows physical against logical space with
 * "Compactar ahora". Captures in docs/ui/screenshots/ (prefix 32x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';
const THIS_MAC = '00000000-0000-7000-8000-000000000001';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

const wizard = (page: Page) => page.getByRole('dialog', { name: 'Nueva tarea' });
const next = (page: Page) => wizard(page).getByRole('button', { name: 'Siguiente' }).click();

async function open(page: Page, hash: string) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(`/${hash}`);
}

test('wizard · create an incremental files task', async ({ page }) => {
  await open(page, '#/tasks');
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /web-01/ }).click();
  await next(page);
  await w.getByRole('radio', { name: 'Ficheros' }).click();
  await w.getByRole('button', { name: 'Abrir var' }).click();
  await w.getByRole('button', { name: 'Abrir www' }).click();
  await w.getByRole('button', { name: 'Usar esta carpeta' }).click();
  await expect(w.getByText(/^Se copiarán/)).toBeVisible();
  await next(page); // schedule
  await next(page); // retention
  await next(page); // destinations
  await expect(w.getByTestId('step-destinations')).toBeVisible();
  await next(page); // options

  // The mode: a zip by default; the incremental one is never selected by itself.
  const picker = w.getByTestId('mode-picker');
  await expect(picker).toBeVisible();
  await expect(picker.getByRole('radio', { name: /Copia completa \(zip\)/ })).toHaveAttribute('aria-checked', 'true');
  await expect(picker.getByRole('radio', { name: /Incremental deduplicada/ })).toHaveAttribute('aria-checked', 'false');
  await expect(picker).toContainText('arka-restore');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/32x-wizard-mode-zip.png` });

  await picker.getByRole('radio', { name: /Incremental deduplicada/ }).click();
  await expect(picker.getByRole('radio', { name: /Incremental deduplicada/ })).toHaveAttribute('aria-checked', 'true');
  // The zip compression is not used; the periodic full read appears.
  await expect(w.getByTestId('mode-no-compression')).toBeVisible();
  await expect(picker.getByText('Leer todos los ficheros cada')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/32x-wizard-mode-incremental.png` });

  await next(page); // summary
  await expect(w.getByText('Incremental deduplicada')).toBeVisible();
  await page.screenshot({ path: `${OUT}/32x-wizard-summary.png` });
  await w.getByRole('button', { name: 'Crear', exact: true }).click();
  await expect(wizard(page)).toHaveCount(0);

  // The new task carries the badge in the Tasks list.
  const row = page.getByRole('row').filter({ hasText: '/var/www' }).filter({ has: page.getByTestId(/^task-incremental-/) });
  await expect(row).toHaveCount(1);
  await expect(row.getByRole('img', { name: 'Copia incremental deduplicada' })).toBeVisible();
});

test('wizard · a database has no backup mode', async ({ page }) => {
  await open(page, '#/tasks');
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /api-02/ }).click();
  await next(page);
  await w.getByRole('checkbox', { name: 'Seleccionar api_test completa' }).click();
  for (let i = 0; i < 4; i++) await next(page);
  await expect(w.getByLabel('Nombre de la tarea')).toBeVisible();
  await expect(w.getByTestId('mode-picker')).toHaveCount(0);
});

test('badges · Tasks, schematic, Registro and the report of an incremental version', async ({ page }) => {
  await open(page, '#/tasks');
  await expect(page.getByTestId('task-incremental-plan-media')).toBeVisible();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/32x-tasks-badge.png` });

  await page.goto('/#/schematic');
  await expect(page.getByTestId('incremental-badge-plan-media')).toBeVisible({ timeout: 8_000 });
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/32x-schematic-badge.png` });

  await page.goto('/#/catalog');
  const bar = page.getByRole('toolbar', { name: 'Filtros' });
  await bar.getByRole('button', { name: /^Tarea/ }).click();
  await page.getByRole('menuitemcheckbox', { name: /^\/volume1\/media/ }).click();
  await page.keyboard.press('Escape');
  const version = page.locator('[data-version][data-status="available"]').first();
  await expect(version.getByTestId('version-incremental')).toContainText(/.+ nuevos de .+/);
  await version.click();
  await expect(page.getByTestId('dedup-stats')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/32x-catalog-incremental.png` });

  await page.getByRole('button', { name: 'Ver informe', exact: true }).click();
  const report = page.getByRole('dialog', { name: /^Informe · \/volume1\/media/ });
  await expect(report.getByTestId('report-dedup')).toContainText('Ficheros reutilizados');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/32x-report-dedup.png` });
});

test('destination · physical against logical space and "Compactar ahora"', async ({ page }) => {
  await open(page, '#/destinations');
  const card = page.getByTestId(`destination-card-${THIS_MAC}`);
  await expect(card.getByTestId(`destination-dedup-line-${THIS_MAC}`)).toContainText(/Ocupa .+ · guarda .+ de versiones · ahorro ×/);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/32x-destination-card.png` });

  await card.click();
  const section = page.getByTestId('destination-detail').getByTestId('destination-dedup');
  await expect(section).toBeVisible();
  await expect(section.getByTestId('destination-dedup-garbage')).toContainText('pendientes de compactar');
  await expect(section).toContainText('Espacio por tarea');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/32x-destination-detail.png` });

  await section.getByTestId('destination-compact').click();
  await expect(section.getByTestId('destination-dedup-garbage')).toHaveText('Nada pendiente de compactar');
});
