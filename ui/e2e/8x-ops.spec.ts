/**
 * The operations (SDD §10.8) against the mock backend: notifications and the webhook, the periodic
 * verification, "Verificar ahora", "Reconstruir el registro" and the export /
 * import of the configuration in XML (with encrypted secrets, a wrong password and
 * conflicts). Reference captures in docs/ui/screenshots/ (prefix 8x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';
const PASSWORD = 'correct horse battery';

async function open(page: Page, hash: string) {
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(`/${hash}`);
}

async function section(page: Page, name: string) {
  await page.getByRole('navigation', { name: 'Secciones de ajustes' }).getByRole('button', { name }).click();
  await page.waitForTimeout(500);
}

test('settings · notifications by kind and a webhook that is tested, saved and removed', async ({ page }) => {
  await open(page, '#/settings');
  await section(page, 'Sistema');
  const kinds = page.getByTestId('notification-kinds');
  await expect(kinds.getByRole('switch', { name: 'Una copia falla' })).toHaveAttribute('aria-checked', 'true');
  const success = kinds.getByRole('switch', { name: 'Una copia termina bien' });
  await expect(success).toHaveAttribute('aria-checked', 'false');
  await success.click();
  await expect(success).toHaveAttribute('aria-checked', 'true');

  const url = page.getByLabel('URL del webhook');
  await url.fill('ftp://nope');
  await expect(page.getByText('Usa una URL que empiece por http:// o https://')).toBeVisible();
  await url.fill('https://example.com/fail');
  await page.getByRole('button', { name: 'Probar' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'El webhook falló' })).toBeVisible();
  await url.fill('https://hooks.example.com/services/T000/B000/s3cr3t');
  await page.getByRole('button', { name: 'Probar' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'El webhook respondió 200' })).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/8x-settings-notifications.png` });
  await page.getByRole('button', { name: 'Guardar', exact: true }).click();
  await expect(page.getByText('https://hooks.example.com/…')).toBeVisible();
  // The secret part of the URL never comes back to the UI.
  await expect(page.getByText(/s3cr3t/)).toHaveCount(0);
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/8x-settings-webhook-saved.png` });
  await page.getByRole('button', { name: 'Quitar' }).click();
  await expect(page.getByLabel('URL del webhook')).toBeVisible();
});

test('settings · periodic verification and "Verificar todo ahora"', async ({ page }) => {
  await open(page, '#/settings');
  await section(page, 'Verificación');
  await expect(page.getByRole('switch', { name: 'Verificar las versiones periódicamente' })).toHaveAttribute('aria-checked', 'true');
  const never = await page.getByText('Nunca', { exact: true }).count();
  await page.getByRole('button', { name: 'Verificar todo ahora' }).click();
  const progress = page.getByRole('progressbar', { name: 'Progreso de la verificación' });
  await expect(progress).toBeVisible({ timeout: 4_000 });
  await section(page, 'Verificación');
  await page.screenshot({ path: `${OUT}/8x-settings-verification-running.png` });
  await expect(progress).toHaveCount(0, { timeout: 30_000 });
  await expect(page.getByRole('button', { name: 'Verificar todo ahora' })).toBeEnabled();
  // "Última: Nunca" now has a date.
  await expect(page.getByText('Nunca', { exact: true })).toHaveCount(never - 1);
  await section(page, 'Verificación');
  await page.screenshot({ path: `${OUT}/8x-settings-verification.png` });
});

test('config · export with encrypted passwords, then import with a wrong password, conflicts and copies', async ({ page }) => {
  await open(page, '#/settings');
  await section(page, 'Configuración');
  await page.getByRole('button', { name: 'Exportar…' }).click();
  const exportDialog = page.getByRole('dialog', { name: 'Exportar la configuración' });
  await expect(exportDialog.getByTestId('export-tree')).toBeVisible();
  await exportDialog.getByRole('radio', { name: 'Cifrar con contraseña' }).click();
  await exportDialog.getByLabel('Contraseña', { exact: true }).fill(PASSWORD);
  await exportDialog.getByLabel('Repite la contraseña').fill(PASSWORD);
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/8x-config-export.png` });
  await exportDialog.getByRole('button', { name: 'Guardar…' }).click();
  await expect(page.getByText(/Configuración exportada en ~\/Downloads\/arka-config-/)).toBeVisible();
  await expect(exportDialog).toHaveCount(0);
  const xml = await page.evaluate(() => (window as unknown as { __arkaLastExport?: string }).__arkaLastExport ?? '');
  expect(xml).toContain('<arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="1"');
  expect(xml).toContain('encrypted="age"');

  await page.getByRole('button', { name: 'Importar…' }).click();
  const importDialog = page.getByRole('dialog', { name: 'Importar una configuración' });
  await importDialog.getByTestId('config-file').setInputFiles({ name: 'arka-config.xml', mimeType: 'application/xml', buffer: Buffer.from(xml) });
  await expect(importDialog.getByText(/lleva las contraseñas cifradas/)).toBeVisible();
  await importDialog.getByLabel('Contraseña').fill('not the password');
  await importDialog.getByRole('button', { name: 'Desbloquear' }).click();
  await expect(importDialog.getByText('La contraseña no es correcta.')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/8x-config-import-password.png` });
  await importDialog.getByLabel('Contraseña').fill(PASSWORD);
  await importDialog.getByRole('button', { name: 'Desbloquear' }).click();

  const items = importDialog.getByTestId('import-items');
  await expect(items).toBeVisible();
  await expect(items.locator('[data-status="conflict"]').first()).toBeVisible();
  // Every server and task already exists here: import them as copies, but keep the settings.
  await importDialog.getByRole('radiogroup', { name: 'Aplicar a todos' }).getByRole('radio', { name: 'Como copia' }).click();
  await items.getByRole('radiogroup', { name: 'Qué hacer con Ajustes' }).getByRole('radio', { name: 'Saltar' }).click();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/8x-config-import-preview.png` });
  await importDialog.getByRole('button', { name: 'Importar', exact: true }).click();
  const result = importDialog.getByTestId('import-result');
  await expect(result.getByText('Configuración importada')).toBeVisible();
  await expect(result.getByText(/tareas en pausa/)).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/8x-config-import-result.png` });
  await result.getByRole('button', { name: 'Hecho' }).click();

  await page.goto('/#/servers');
  // The card may travel between "Sin grupo" and its new group; wait for the single copy.
  await expect(page.getByRole('article', { name: /web-01 \(2\)/ })).toHaveCount(1);
});

test('config · "Exportar este grupo…" from the menu of a group', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Acciones del grupo Producción' }).click();
  await page.getByRole('menuitem', { name: 'Exportar este grupo…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Exportar la configuración' });
  await expect(dialog.getByRole('checkbox', { name: 'Producción' })).toHaveAttribute('aria-checked', 'true');
  await expect(dialog.getByRole('checkbox', { name: 'Ajustes de la app' })).toHaveAttribute('aria-checked', 'false');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/8x-config-export-group.png` });
  await dialog.getByRole('button', { name: 'Guardar…' }).click();
  await expect(page.getByText(/Configuración exportada en/)).toBeVisible();
  const xml = await page.evaluate(() => (window as unknown as { __arkaLastExport?: string }).__arkaLastExport ?? '');
  expect(xml).not.toContain('<secret');
  expect(xml).not.toContain('<settings');
});

test('config · the export tree picks destinations no task uses and locks the ones a task brings', async ({ page }) => {
  await open(page, '#/settings');
  await section(page, 'Configuración');
  await page.getByRole('button', { name: 'Exportar…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Exportar la configuración' });
  const destinations = dialog.getByTestId('export-destinations');
  await expect(destinations).toBeVisible();
  // Este Mac always travels with the settings: it is not listed.
  await expect(destinations.getByRole('checkbox', { name: 'Macintosh HD' })).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Nada' }).click();
  await dialog.getByRole('checkbox', { name: 'Ajustes de la app' }).uncheck();
  const nas = destinations.getByRole('checkbox', { name: 'NAS oficina' });
  await expect(nas).toBeEnabled();
  await nas.click();
  await expect(dialog.getByRole('status')).toContainText('1 destinos');
  // A selected task brings its destinations: they are ticked and cannot be unticked.
  await dialog.getByRole('checkbox', { name: 'Producción' }).click();
  const usb = destinations.getByRole('checkbox', { name: 'Pendrive azul' });
  await expect(usb).toHaveAttribute('aria-checked', 'true');
  await expect(usb).toBeDisabled();
  await expect(destinations.getByText('Lo usa una tarea marcada').first()).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/8x-config-export-destinations.png` });
  await dialog.getByRole('button', { name: 'Guardar…' }).click();
  await expect(page.getByText(/Configuración exportada en/)).toBeVisible();
});

test('registro · "Verificar ahora", the damaged line and "Reconstruir el registro"', async ({ page }) => {
  await open(page, '#/catalog');
  const row = page.locator('[data-status="available"]').first();
  await row.hover();
  await row.getByRole('button', { name: /Acciones de/ }).click();
  await page.getByRole('menuitem', { name: 'Verificar ahora' }).click();
  await expect(page.getByText(/íntegra, el SHA-256 coincide|no coincide/)).toBeVisible({ timeout: 5_000 });
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/8x-catalog-verify.png` });

  // The schematic: nas-media keeps a corrupt version, its line says so.
  await page.goto('/#/schematic');
  await expect(page.getByText('1 versión dañada').first()).toBeVisible({ timeout: 8_000 });
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/8x-schematic-damaged.png` });

  await page.keyboard.press('Meta+k');
  await page.getByPlaceholder(/Buscar|Escribe/).fill('reconstruir');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/8x-palette-ops.png` });
  await page.getByRole('option', { name: 'Reconstruir el registro…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Reconstruir el registro' });
  const preview = dialog.getByTestId('rebuild-preview');
  await expect(preview.getByText('Se añadirán al registro')).toBeVisible();
  await expect(preview.getByText('Se marcarán como desaparecidas')).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/8x-rebuild-preview.png` });
  await dialog.getByRole('button', { name: 'Aplicar cambios' }).click();
  await expect(page.getByText(/Registro reconstruido: 2 añadidas, 1 desaparecidas/)).toBeVisible();
  // Idempotent: a second scan finds nothing to do.
  await page.keyboard.press('Meta+k');
  await page.getByPlaceholder(/Buscar|Escribe/).fill('reconstruir');
  await page.getByRole('option', { name: 'Reconstruir el registro…' }).click();
  await expect(page.getByText('El registro ya coincide con el repositorio.')).toBeVisible();
});
