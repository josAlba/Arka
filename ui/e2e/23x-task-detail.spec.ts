/**
 * Task detail view (SDD §14.4): a row and a card open it, the row's own controls do not,
 * back/forward and "← Tareas" walk back, ⌘K "Ver tarea", and the reference captures.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page) {
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/#/tasks');
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
}

const detail = (page: Page) => page.getByTestId('task-detail');

test('a row opens the task detail; its controls keep their behaviour', async ({ page }) => {
  await open(page);
  const row = page.getByTestId('task-row').filter({ hasText: 'shop' }).first();
  const planId = await row.getAttribute('data-plan');

  // The ⋯ menu opens its menu and does not navigate.
  await row.getByRole('button', { name: /^Más acciones de/ }).click();
  await expect(page.getByRole('menu')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/#\/tasks$/);
  // The switch toggles, without navigating.
  await row.getByRole('switch').click();
  await expect(page).toHaveURL(/#\/tasks$/);
  await row.getByRole('switch').click();

  await row.click({ position: { x: 300, y: 20 } });
  await expect(page).toHaveURL(new RegExp(`#/tasks/${planId}$`));
  await expect(detail(page)).toBeVisible();
  await expect(detail(page).getByRole('heading', { level: 1 })).toContainText('shop');
  for (const section of ['task-status', 'task-schedule', 'task-retention', 'task-destinations', 'task-versions', 'task-runs', 'task-trend', 'task-source']) {
    await expect(page.getByTestId(section)).toBeVisible();
  }
  await expect(page.getByTestId('task-run').first()).toBeVisible();
  await expect(page.getByTestId('task-destination').first()).toContainText('Principal');

  // A recent run opens its Gantt + log.
  await page.getByTestId('task-run').first().click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(detail(page)).toBeVisible();

  // Back and forward.
  await page.goBack();
  await expect(page).toHaveURL(/#\/tasks$/);
  await page.goForward();
  await expect(detail(page)).toBeVisible();
  // "← Tareas".
  await page.getByRole('button', { name: 'Volver a Tareas' }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
});

test('keyboard: Enter on a row or a card opens it; Escape goes back', async ({ page }) => {
  await open(page);
  const row = page.getByTestId('task-row').first();
  await row.focus();
  await page.keyboard.press('Enter');
  await expect(detail(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/#\/tasks$/);

  await page.getByRole('radio', { name: 'Tarjetas' }).click();
  const card = page.getByTestId('task-card').first();
  await card.focus();
  await page.keyboard.press('Enter');
  await expect(detail(page)).toBeVisible();
});

test('⌘K "Ver tarea" opens the detail; a direct link falls back to the list', async ({ page }) => {
  await page.addInitScript(() => localStorage.clear());
  await page.goto('/#/schematic');
  await expect(page.locator('.react-flow__node').first()).toBeVisible();
  await page.keyboard.press('ControlOrMeta+k');
  const palette = page.getByRole('dialog', { name: 'Paleta de comandos' });
  await expect(palette).toBeVisible();
  await page.keyboard.type('ver tarea www');
  await palette.getByRole('option', { name: /Ver tarea \/var\/www/ }).click();
  await expect(detail(page)).toBeVisible();
  await expect(page).toHaveURL(/#\/tasks\/.+/);

  // Landing on a detail directly: "Volver" goes to the list, not out of the app.
  const url = page.url();
  await page.goto('about:blank');
  await page.goto(url);
  await expect(detail(page)).toBeVisible();
  await page.getByRole('button', { name: 'Volver a Tareas' }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
});

test('captures · task detail', async ({ page }) => {
  await open(page);
  await page.getByTestId('task-row').filter({ hasText: 'shop' }).first().click({ position: { x: 300, y: 20 } });
  await expect(page.getByTestId('task-run').first()).toBeVisible();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/23x-task-detail.png` });
  await page.getByTestId('task-source').scrollIntoViewIfNeeded();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/23x-task-detail-bottom.png` });
});

test('Preparando says what it is doing and what the walk of the source found', async ({ page }) => {
  await open(page);
  await page.getByTestId('task-row').filter({ hasText: '/var/www' }).first().click({ position: { x: 300, y: 20 } });
  await expect(detail(page)).toBeVisible();
  await detail(page).getByRole('button', { name: /^Copiar ahora/ }).first().click();
  const status = page.getByTestId('task-status');
  // While it walks the source: the step, an indeterminate bar, the files and bytes found and
  // the folder being read; no "0 %".
  await expect(status.getByTestId('preparing-step')).toHaveText('Recorriendo el origen', { timeout: 15_000 });
  await expect(status.getByTestId('preparing-found')).toHaveText(/^[\d\s.]+ ficheros? · [\d,.]+ [KMGT]?B$/);
  await expect(status.getByRole('progressbar', { name: /Preparando · Recorriendo el origen/ })).toBeVisible();
  await expect(status.getByText('0 %')).toHaveCount(0);
  const dock = page.getByRole('region', { name: 'Copias en curso' });
  await expect(dock.getByTestId('dock-preparing')).toHaveAttribute('title', /^Recorriendo el origen · .+ ficheros? · /);
  await expect(dock.getByTestId('dock-preparing')).toContainText(/ficheros? · /);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/23x-task-preparing.png` });
});
