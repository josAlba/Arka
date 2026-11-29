/**
 * A server of this computer (SDD §6.2): with only local accesses the host is optional, the
 * Local access chooses its folder (a removable volume is recognised) and a new server offers
 * «Crear tarea de esta carpeta». Captures in docs/ui/screenshots/ (prefix 30x-).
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

test('local server · optional host, folder on a USB stick and a task from it', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const editor = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await editor.getByLabel('Nombre').fill('fotos-casa');
  await editor.getByRole('button', { name: /^Local/ }).click();
  // The host says it is optional instead of an error.
  await expect(editor.getByText('Opcional: con solo accesos locales el servidor es este equipo.')).toBeVisible();
  const local = editor.getByRole('region', { name: 'Local' });
  await local.getByLabel('Carpeta').fill('/Volumes/FOTOS/Fotos');
  await expect(local.getByTestId('local-folder-removable')).toContainText('FOTOS');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/30x-local-server-editor.png` });

  // A network access makes the host required again.
  await editor.getByRole('button', { name: /^SFTP/ }).click();
  await editor.getByRole('button', { name: 'Añadir servidor' }).click();
  await expect(editor.getByText('Indica la IP o el nombre del host')).toBeVisible();
  await editor.getByRole('button', { name: 'Quitar el acceso SFTP' }).click();

  await editor.getByRole('button', { name: 'Añadir servidor' }).click();
  await expect(editor).toHaveCount(0);
  const card = page.getByRole('article', { name: /fotos-casa/ });
  await expect(card).toBeVisible();
  await expect(card.getByTestId('server-card-folder')).toContainText('/Volumes/FOTOS/Fotos');
  await expect(card).toContainText('localhost');

  await page.getByRole('button', { name: 'Crear tarea de esta carpeta' }).click();
  const wizard = page.getByRole('dialog', { name: /Nueva tarea/ });
  await expect(wizard).toBeVisible();
  await expect(wizard.getByLabel('Carpeta que se copia')).toHaveValue('/Volumes/FOTOS/Fotos');
  await expect(wizard.getByTestId('removable-source')).toBeVisible();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/30x-local-server-task.png` });
});
