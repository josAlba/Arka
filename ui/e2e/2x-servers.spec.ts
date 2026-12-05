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

/** "Nuevo servidor": the alias and host, and on to "¿Qué quieres configurar?". */
async function newServer(page: Page, name: string, host: string) {
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const wizard = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await wizard.getByLabel('Alias', { exact: true }).fill(name);
  await wizard.getByLabel('Host', { exact: true }).fill(host);
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await expect(wizard.locator('[data-step-title]')).toHaveText('¿Qué quieres configurar?');
  return wizard;
}

test('servers · register with SFTP, trust the host key (TOFU) and see it online', async ({ page }) => {
  await open(page, '#/servers');
  const wizard = await newServer(page, 'backup-02', 'backup-02.lan');
  await wizard.getByRole('button', { name: /^SFTP \/ SSH/ }).click();
  await wizard.getByLabel('Usuario', { exact: true }).fill('arka');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/2x-servers-editor.png` });
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await expect(wizard.locator('[data-step-title]')).toHaveText('SFTP / SSH · Saltar por un bastión');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();

  await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
  await page.waitForTimeout(650);
  await page.screenshot({ path: `${OUT}/2x-servers-test-handshake.png` });

  const tofu = page.getByRole('dialog', { name: 'Primera conexión con backup-02.lan' });
  await expect(tofu).toBeVisible({ timeout: 5_000 });
  await expect(tofu.getByText('ED25519', { exact: true })).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/2x-servers-tofu.png` });
  await tofu.getByRole('button', { name: 'Confiar' }).click();
  await expect(tofu).toHaveCount(0);
  await expect(wizard.getByText('De confianza')).toBeVisible();

  await wizard.getByRole('button', { name: 'Guardar acceso' }).click();
  await wizard.getByRole('button', { name: 'Finalizar' }).click();
  await expect(wizard).toHaveCount(0);
  await expect(page.getByRole('article', { name: /backup-02.*En línea/ })).toBeVisible({ timeout: 5_000 });
});

test('servers · a failing test explains why', async ({ page }) => {
  await open(page, '#/servers');
  const wizard = await newServer(page, 'db-old', 'db-old.invalid');
  await wizard.getByRole('button', { name: /^MySQL \/ MariaDB/ }).click();
  await expect(wizard.getByRole('radio', { name: 'Directamente' })).toBeChecked();
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByLabel('Usuario', { exact: true }).fill('backup');
  await wizard.getByLabel('Contraseña', { exact: true }).fill('secret');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
  await expect(wizard.getByText('MySQL no responde')).toBeVisible({ timeout: 5_000 });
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
