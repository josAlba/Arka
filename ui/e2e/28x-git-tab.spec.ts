/**
 * The Git tab (SDD §14.2, §14.10): one table of every repository with its live state, filters,
 * sorting and detection; a row opens the Git view. Reference capture 28x-.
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
  // «Servidores ▾» in the top bar holds the server views (SDD §14.2).
  await page.getByRole('navigation', { name: 'Secciones' }).getByRole('button', { name: 'Servidores' }).click();
  await page.getByRole('menuitem', { name: 'Git' }).click();
  await expect(page).toHaveURL(/#\/git$/);
  await expect(page.getByTestId('git-table')).toBeVisible();
}

test('the table lists every repository with its live state and opens the Git view', async ({ page }) => {
  await open(page);
  const rows = page.getByTestId('git-row');
  await expect(rows).toHaveCount(2);
  const shop = rows.filter({ hasText: '/var/www/shop' });
  await expect(shop).toContainText('main');
  await expect(shop).toContainText(/modificado/);
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/28x-git-tab.png` });

  // "Con cambios" keeps only the dirty ones; search by path.
  await page.getByTestId('git-filter-changes').click();
  await expect(rows.filter({ hasText: '/var/www/shop' })).toHaveCount(1);
  await page.getByTestId('git-filter-changes').click();
  await page.getByRole('searchbox', { name: 'Buscar por ruta o rama' }).fill('legacy');
  await expect(rows).toHaveCount(1);
  await page.getByRole('searchbox', { name: 'Buscar por ruta o rama' }).fill('');

  // Sorting by path, descending.
  await page.getByRole('button', { name: 'Ordenar por Ruta' }).click();
  await page.getByRole('button', { name: 'Ordenar por Ruta' }).click();
  await expect(rows.first()).toContainText('/var/www/shop');

  // A row (keyboard) opens the Git view of that repository.
  await shop.focus();
  await page.keyboard.press('Enter');
  const win = page.getByTestId('git-window');
  await expect(win).toBeVisible();
  await expect(win.getByTestId('git-branch')).toHaveText('main');
});

test('"Detectar repositorios" finds the new one on a server', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Detectar repositorios' }).click();
  await page.getByRole('menuitem', { name: 'En todos los servidores' }).click();
  await expect(page.getByText('1 repositorio nuevo')).toBeVisible();
  await expect(page.getByTestId('git-row')).toHaveCount(3);
});
