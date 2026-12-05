/**
 * A database access that uses the user and password of SFTP (SDD §6.2): on by default when
 * the server has an SFTP login with a password, a reference (no password of its own) that
 * survives editing. Captures in docs/ui/screenshots/ (prefix 31x-).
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

test('shared login · MySQL uses the user and password of SFTP', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const wizard = page.getByRole('dialog', { name: 'Nuevo servidor' });
  const title = wizard.locator('[data-step-title]');
  await wizard.getByLabel('Alias', { exact: true }).fill('hosting-01');
  await wizard.getByLabel('Host', { exact: true }).fill('hosting-01.lan');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: /^SFTP \/ SSH/ }).click();
  await wizard.getByLabel('Usuario', { exact: true }).fill('cliente');
  await wizard.getByRole('radio', { name: 'Contraseña' }).click();
  await wizard.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await expect(title).toHaveText('SFTP / SSH · Saltar por un bastión');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: 'Guardar sin probar' }).click();
  await expect(title).toHaveText('Accesos de hosting-01');

  await wizard.getByRole('button', { name: 'Añadir otro acceso' }).click();
  await wizard.getByRole('button', { name: /^MySQL \/ MariaDB/ }).click();
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await expect(title).toHaveText('MySQL / MariaDB · Usuario de la base de datos');
  const toggle = wizard.getByRole('switch', { name: 'Usar el usuario y la contraseña de SFTP' });
  await expect(toggle).toBeChecked();
  await expect(wizard.getByTestId('shared-login')).toContainText('Entra como cliente');
  await expect(wizard.getByLabel('Contraseña', { exact: true })).toHaveCount(0);
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/31x-shared-login-editor.png` });

  // Typing another login is one click away.
  await toggle.click();
  await expect(wizard.getByLabel('Contraseña', { exact: true })).toBeVisible();
  await toggle.click();

  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: 'Guardar sin probar' }).click();
  await wizard.getByRole('button', { name: 'Finalizar' }).click();
  await expect(wizard).toHaveCount(0);
  const card = page.getByRole('article', { name: /hosting-01/ });
  await expect(card).toBeVisible();

  // Changing the access keeps the reference.
  await card.getByRole('button', { name: 'Añadir acceso' }).click();
  const edit = page.getByRole('dialog', { name: 'Añadir acceso a hosting-01' });
  await edit.getByRole('button', { name: /^MySQL \/ MariaDB.*Configurado/ }).click();
  await edit.getByRole('button', { name: 'Siguiente' }).click();
  await edit.getByRole('button', { name: 'Siguiente' }).click();
  await expect(edit.getByRole('switch', { name: 'Usar el usuario y la contraseña de SFTP' })).toBeChecked();
});
