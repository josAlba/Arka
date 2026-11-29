/** The KPI strip as shortcuts (SDD §14.2): each figure opens what is behind it. */
import { expect, test, type Page } from '@playwright/test';

test.use({ locale: 'es-ES' });

async function open(page: Page) {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => localStorage.clear());
  // The KPI figures count up from 0 (CountUp `fromZero`): read right after they appear, they
  // still say "0". With reduced motion they show their value at once, so the figure read is the
  // one the filter must match.
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await expect(page.getByTestId('kpi-errors')).toBeVisible();
}

test('"con error" and "con aviso" filter Tareas by state', async ({ page }) => {
  await open(page);
  const errors = Number((await page.getByTestId('kpi-errors').locator('.num').first().textContent()) ?? '0');
  await page.getByTestId('kpi-errors').click();
  await expect(page).toHaveURL(/#\/tasks$/);
  await expect(page.getByTestId('tasks-state-filter')).toContainText('con error');
  await expect(page.getByTestId('task-row')).toHaveCount(errors);
  await page.getByRole('button', { name: 'Quitar el filtro de estado' }).click();
  await expect(page.getByTestId('tasks-state-filter')).toHaveCount(0);

  await page.goBack();
  await expect(page.getByTestId('kpi-warnings')).toBeVisible();
  await page.getByTestId('kpi-warnings').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('tasks-state-filter')).toContainText('con aviso');
});

test('"copiando" opens the task being copied; free space opens the Este Mac panel; the padlocks, Destinos', async ({ page }) => {
  await open(page);
  await page.getByTestId('kpi-free').click();
  await expect(page.getByTestId('mac-destinations')).toBeVisible();
  await page.getByTestId('kpi-copying').click();
  await expect(page.getByTestId('task-detail')).toBeVisible();
  await page.goBack();
  await page.getByTestId('kpi-encrypted').click();
  await expect(page).toHaveURL(/#\/destinations$/);
});
