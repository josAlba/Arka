/**
 * Servidores, Ajustes and the Mac silhouettes against the mock backend:
 * flows (register with TOFU, failing test, blocked delete) and the reference
 * captures in docs/ui/screenshots/ (prefix 2x-).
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

test('servers · overview', async ({ page }) => {
  await open(page, '#/servers');
  await expect(page.getByRole('article', { name: /web-01/ })).toBeVisible();
  await page.waitForTimeout(1600);
  await page.screenshot({ path: `${OUT}/2x-servers.png` });
});

test('servers · register with SFTP, trust the host key (TOFU) and see it online', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const editor = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await editor.getByLabel('Nombre').fill('backup-02');
  await editor.getByLabel('Host').fill('backup-02.lan');
  await editor.getByRole('button', { name: /^SFTP/ }).click();
  const sftp = editor.getByRole('region', { name: 'SFTP' });
  await sftp.getByLabel('Usuario').fill('arka');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/2x-servers-editor.png` });

  await sftp.getByRole('button', { name: 'Probar acceso' }).click();
  await page.waitForTimeout(650);
  await page.screenshot({ path: `${OUT}/2x-servers-test-handshake.png` });

  const tofu = page.getByRole('dialog', { name: 'Primera conexión con backup-02.lan' });
  await expect(tofu).toBeVisible({ timeout: 5_000 });
  await expect(tofu.getByText('ED25519', { exact: true })).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/2x-servers-tofu.png` });
  await tofu.getByRole('button', { name: 'Confiar' }).click();
  await expect(tofu).toHaveCount(0);
  await expect(sftp.getByText(/Huella de confianza/)).toBeVisible();

  await editor.getByRole('button', { name: 'Añadir servidor' }).click();
  await expect(editor).toHaveCount(0);
  await expect(page.getByRole('article', { name: /backup-02.*En línea/ })).toBeVisible({ timeout: 5_000 });
});

test('servers · a failing test explains why', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const editor = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await editor.getByLabel('Nombre').fill('db-old');
  await editor.getByLabel('Host').fill('db-old.invalid');
  await editor.getByRole('button', { name: /^MySQL/ }).click();
  const mysql = editor.getByRole('region', { name: 'MySQL' });
  await mysql.getByLabel('Usuario').fill('backup');
  await mysql.getByLabel('Contraseña').fill('secret');
  await mysql.getByRole('button', { name: 'Probar acceso' }).click();
  await expect(mysql.getByText('MySQL no responde')).toBeVisible({ timeout: 5_000 });
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/2x-servers-test-error.png` });
});

test('servers · delete is blocked while the server has tasks', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Acciones de web-01' }).click();
  await page.getByRole('menuitem', { name: 'Eliminar' }).click();
  const dialog = page.getByRole('dialog', { name: 'web-01 todavía tiene tareas' });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByText('shop (MySQL)')).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/2x-servers-delete-blocked.png` });
  await dialog.getByRole('button', { name: 'Ver sus tareas' }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
});

test('settings · sections and diagnostics', async ({ page }) => {
  await open(page, '#/settings');
  await expect(page.getByRole('heading', { name: 'Repositorio' })).toBeVisible();
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/2x-settings.png` });
  const nav = page.getByRole('navigation', { name: 'Secciones de ajustes' });
  await nav.getByRole('button', { name: 'Ejecución' }).click();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/2x-settings-execution.png` });
  await nav.getByRole('button', { name: 'Apariencia' }).click();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/2x-settings-appearance.png` });
  await nav.getByRole('button', { name: 'Diagnóstico' }).click();
  await expect(page.getByRole('button', { name: 'Copiar diagnóstico' })).toBeInViewport();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/2x-settings-diagnostics.png` });
});

test('settings · a change is saved and confirmed', async ({ page }) => {
  await open(page, '#/settings');
  await page.getByRole('switch', { name: 'Una copia termina bien' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'Guardado' })).toBeVisible();
  await expect(page.getByRole('switch', { name: 'Una copia termina bien' })).toHaveAttribute('data-state', 'checked');
});

test('schematic · the Mac node and panel with the new silhouette', async ({ page }) => {
  await open(page, '');
  const mac = page.locator('.react-flow__node[data-id="mac"]');
  await expect(mac).toBeVisible();
  await page.waitForTimeout(3200);
  const box = await mac.boundingBox();
  if (box) {
    await page.screenshot({
      path: `${OUT}/2x-mac-node.png`,
      clip: { x: box.x - 24, y: box.y - 24, width: box.width + 48, height: box.height + 48 },
    });
  }
  await mac.click();
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/2x-mac-panel.png` });
});
