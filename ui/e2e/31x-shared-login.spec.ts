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
  const editor = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await editor.getByLabel('Nombre').fill('hosting-01');
  await editor.getByLabel('Host').fill('hosting-01.lan');
  await editor.getByRole('button', { name: /^SFTP/ }).click();
  const sftp = editor.getByRole('region', { name: 'SFTP' });
  await sftp.getByLabel('Usuario').fill('cliente');
  await sftp.getByRole('radio', { name: 'Contraseña' }).click();
  await sftp.getByLabel('Contraseña').fill('s3cret');

  await editor.getByRole('button', { name: /^MySQL/ }).click();
  const mysql = editor.getByRole('region', { name: 'MySQL' });
  const toggle = mysql.getByRole('switch', { name: 'Usar el usuario y la contraseña de SFTP' });
  await expect(toggle).toBeChecked();
  await expect(mysql.getByTestId('shared-login')).toContainText('Entra como cliente');
  await expect(mysql.getByLabel('Contraseña', { exact: true })).toHaveCount(0);
  await mysql.getByTestId('shared-login').scrollIntoViewIfNeeded();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/31x-shared-login-editor.png` });

  // Typing another login is one click away.
  await toggle.click();
  await expect(mysql.getByLabel('Contraseña', { exact: true })).toBeVisible();
  await toggle.click();

  await editor.getByRole('button', { name: 'Añadir servidor' }).click();
  await expect(editor).toHaveCount(0);
  const card = page.getByRole('article', { name: /hosting-01/ });
  await expect(card).toBeVisible();

  // Editing keeps the reference.
  await page.getByRole('button', { name: 'Acciones de hosting-01' }).click();
  await page.getByRole('menuitem', { name: 'Editar' }).click();
  const edit = page.getByRole('dialog', { name: /hosting-01/ });
  await expect(edit.getByRole('region', { name: 'MySQL' }).getByRole('switch', { name: 'Usar el usuario y la contraseña de SFTP' })).toBeChecked();
});
