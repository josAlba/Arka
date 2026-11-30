/**
 * A server of this computer (SDD §6.2): «Es este equipo» fills the host, the Local access
 * chooses its folder (a removable volume is recognised) and the wizard ends offering «Crear una
 * tarea de copia» at that folder. Captures in docs/ui/screenshots/ (prefix 30x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

async function open(page: Page, hash: string) {
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(`/${hash}`);
}

test('local server · this computer, a folder on a USB stick and a task from it', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const wizard = page.getByRole('dialog', { name: 'Nuevo servidor' });
  const title = wizard.locator('[data-step-title]');
  await wizard.getByLabel('Alias', { exact: true }).fill('fotos-casa');
  // "Es este equipo" fills the host.
  await wizard.getByRole('button', { name: 'Es este equipo' }).click();
  await expect(wizard.getByLabel('Host', { exact: true })).toHaveValue('localhost');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: /^Carpeta de este equipo/ }).click();
  await expect(title).toHaveText('Carpeta de este equipo · La carpeta');
  await wizard.getByLabel('Carpeta').fill('/Volumes/FOTOS/Fotos');
  await expect(wizard.getByTestId('local-folder-removable')).toContainText('FOTOS');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/30x-local-server-editor.png` });

  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: 'Guardar sin probar' }).click();
  await expect(title).toHaveText('Accesos de fotos-casa');
  // (The card behind the wizard is hidden from the accessibility tree.)
  const card = page.getByTestId('server-card').filter({ hasText: 'fotos-casa' });
  await expect(card.getByTestId('server-card-folder')).toContainText('/Volumes/FOTOS/Fotos');
  await expect(card).toContainText('localhost');

  // "Crear una tarea de copia" opens the task wizard at that folder.
  await wizard.getByRole('button', { name: 'Crear una tarea de copia' }).click();
  await expect(wizard).toHaveCount(0);
  const task = page.getByRole('dialog', { name: /Nueva tarea/ });
  await expect(task).toBeVisible();
  await expect(task.getByLabel('Carpeta que se copia')).toHaveValue('/Volumes/FOTOS/Fotos');
  await expect(task.getByTestId('removable-source')).toBeVisible();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/30x-local-server-task.png` });
});
