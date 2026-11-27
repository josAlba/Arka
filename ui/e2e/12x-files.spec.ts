/**
 * The server panel of the schematic (G-panel) and the server file explorer (SDD §14.12)
 * against the mock backend: the panel and its slots, browsing, folders, renames, the editor
 * (secrets warning, ⌘S, the save conflict with its diff), deletions with their impact,
 * drag-and-drop uploads with conflicts, the transfer queue and "Versiones en las copias",
 * plus the reference captures in docs/ui/screenshots/ (prefix 12x-).
 */
import { expect, test, type Locator, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

async function openSchematic(page: Page, theme: 'dark' | 'light' = 'dark') {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto('/');
  await expect(page.locator('.react-flow__node[data-id="s:srv-web-01"]')).toBeVisible();
  await page.waitForTimeout(600);
}

async function openPanel(page: Page, serverId: string, name: string) {
  await page.locator(`.react-flow__node[data-id="s:${serverId}"]`).click({ position: { x: 40, y: 20 } });
  const panel = page.getByRole('complementary', { name });
  await expect(panel.getByTestId('server-panel-accesses')).toBeVisible();
  return panel;
}

async function openExplorer(page: Page): Promise<Locator> {
  await openSchematic(page);
  const panel = await openPanel(page, 'srv-web-01', 'web-01');
  await panel.getByRole('button', { name: 'Explorar ficheros' }).click();
  const win = page.getByTestId('files-window');
  await expect(win.getByTestId('entry-shop')).toBeVisible();
  return win;
}

test('server panel · health, accesses with their locks, tasks and the actions of the slots', async ({ page }) => {
  await openSchematic(page);
  const panel = await openPanel(page, 'srv-web-01', 'web-01');
  await expect(panel.getByRole('heading', { name: 'Estado' })).toBeVisible();
  const accesses = panel.getByTestId('server-panel-accesses');
  await expect(accesses.getByText('SFTP', { exact: true })).toBeVisible();
  await expect(accesses.locator('[data-transit="encrypted"]').first()).toBeVisible();
  await expect(panel.getByRole('button', { name: /^Abrir shop/ })).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Explorar ficheros' })).toBeEnabled();
  await expect(panel.getByRole('button', { name: 'Restaurar a un momento…' })).toBeEnabled();
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/12x-server-panel.png` });
  // A task of the list opens its own panel.
  await panel.getByRole('button', { name: /^Abrir shop/ }).click();
  await expect(page.getByRole('complementary', { name: 'shop' })).toBeVisible();
  // A database-only server: the explorer is off and says why; plain TLS shows an open lock.
  await page.keyboard.press('Escape');
  const crm = await openPanel(page, 'srv-crm-db', 'crm-db');
  await expect(crm.getByRole('button', { name: 'Explorar ficheros' })).toBeDisabled();
  await expect(crm.getByTestId('server-panel-accesses').locator('[data-transit="plain"]')).toBeVisible();
});

test('files · browse, create, rename and the editor with its secret warning', async ({ page }) => {
  const win = await openExplorer(page);
  await expect(win.getByRole('button', { name: /\/var\/www \(SFTP\)/ })).toHaveAttribute('aria-current', 'location');
  await win.getByTestId('entry-shop').dblclick();
  await expect(win.getByTestId('entry-README.md')).toBeVisible();
  await page.screenshot({ path: `${OUT}/12x-files-explorer.png` });

  // New folder, then rename it (an invalid name is refused before reaching the server).
  await win.getByRole('button', { name: 'Nueva carpeta' }).click();
  const folder = page.getByRole('dialog', { name: /^Nueva carpeta en \/var\/www\/shop/ });
  await folder.getByRole('textbox').fill('a/b');
  await expect(folder.getByText('Sin «/», «\\» ni caracteres de control')).toBeVisible();
  await folder.getByRole('textbox').fill('assets');
  await folder.getByRole('button', { name: 'Crear' }).click();
  await expect(win.getByTestId('entry-assets')).toBeVisible();
  await win.getByRole('button', { name: 'Acciones de assets' }).click();
  await page.getByRole('menuitem', { name: 'Renombrar' }).click();
  const rename = page.getByRole('dialog', { name: 'Renombrar assets' });
  await rename.getByRole('textbox').fill('static');
  await rename.getByRole('button', { name: 'Renombrar' }).click();
  await expect(win.getByTestId('entry-static')).toBeVisible();

  // .env opens with the discreet warning.
  await win.getByTestId('entry-.env').dblclick();
  await expect(win.getByTestId('secret-warning')).toBeVisible();
  await expect(win.getByTestId('file-editor')).toContainText('DB_DATABASE=shop');
  await page.screenshot({ path: `${OUT}/12x-files-editor.png` });
});

test('files · ⌘S saves, and a change on the server is a conflict with its diff', async ({ page }) => {
  const win = await openExplorer(page);
  await win.getByTestId('entry-shop').dblclick();
  await win.getByTestId('entry-README.md').dblclick();
  const editor = win.getByTestId('file-editor');
  await expect(editor).toContainText('# Tienda');
  await editor.click();
  await page.keyboard.press('ControlOrMeta+End');
  await page.keyboard.type('\nNotas del despliegue.');
  await expect(win.getByRole('tab', { name: 'README.md' }).locator('..').getByLabel('Cambios sin guardar')).toBeVisible();
  await page.keyboard.press('ControlOrMeta+s');
  await expect(page.getByText('README.md guardado')).toBeVisible();

  // Someone else edits it on the server; our next save must not overwrite it silently.
  await page.evaluate(() => {
    const files = (globalThis as unknown as { __arkaFiles: { touch(s: string, p: string, c: string): void } }).__arkaFiles;
    files.touch('srv-web-01', '/var/www/shop/README.md', '# Tienda\n\nCambiado por otra persona.\n');
  });
  await editor.click();
  await page.keyboard.type('\nUna línea más.');
  await page.keyboard.press('ControlOrMeta+s');
  const conflict = win.getByTestId('save-conflict');
  await expect(conflict).toContainText('Alguien ha cambiado README.md en el servidor');
  await conflict.getByRole('button', { name: 'Ver diferencias' }).click();
  const diff = page.getByRole('dialog', { name: 'Diferencias · README.md' });
  await expect(diff.getByTestId('file-diff')).toContainText('Cambiado por otra persona.');
  await page.screenshot({ path: `${OUT}/12x-files-conflict.png` });
  await page.keyboard.press('Escape');
  await conflict.getByRole('button', { name: 'Sobrescribir' }).click();
  await expect(conflict).toHaveCount(0);
  await expect(page.getByText('README.md guardado').first()).toBeVisible();
});

test('files · deletion is confirmed with what it removes and the backup that includes it', async ({ page }) => {
  const win = await openExplorer(page);
  await win.getByTestId('entry-blog').click();
  await page.keyboard.press('Delete');
  const dialog = page.getByRole('dialog', { name: '¿Eliminar blog?' });
  const preview = dialog.getByTestId('delete-preview');
  await expect(preview).toContainText('3 ficheros y 5 carpetas');
  await expect(preview).toContainText('/var/www (SFTP)');
  await page.screenshot({ path: `${OUT}/12x-files-delete.png` });
  await dialog.getByRole('button', { name: 'Eliminar' }).click();
  await expect(win.getByTestId('entry-blog')).toHaveCount(0, { timeout: 10_000 });
  await expect(win.getByTestId('entry-shop')).toBeVisible();
});

test('files · dropping files uploads them, with conflicts and the transfer queue', async ({ page }) => {
  const win = await openExplorer(page);
  await win.getByTestId('entry-shop').dblclick();
  await expect(win.getByTestId('entry-public')).toBeVisible();
  // Drag two files from the "Finder" onto the folder `public` (index.php already exists there).
  const target = win.getByTestId('entry-public');
  const box = await target.boundingBox();
  if (!box) throw new Error('row');
  const dataTransfer = await page.evaluateHandle(() => {
    const dt = new DataTransfer();
    dt.items.add(new File(['<?php echo 2;'], 'index.php', { type: 'application/x-php' }));
    dt.items.add(new File(['%PDF'], 'informe.pdf', { type: 'application/pdf' }));
    return dt;
  });
  const at = { clientX: box.x + box.width / 3, clientY: box.y + box.height / 2 };
  await target.dispatchEvent('dragover', { dataTransfer, ...at });
  await expect(target).toHaveClass(/ring-info/);
  await expect(win.getByText('Suelta para subir a public')).toBeVisible();
  await target.dispatchEvent('drop', { dataTransfer, ...at });
  const conflicts = page.getByRole('dialog', { name: 'Subir a /var/www/shop/public' });
  await expect(conflicts.getByTestId('upload-conflicts')).toContainText('index.php');
  await conflicts.getByRole('radio', { name: 'Conservar ambos' }).click();
  await conflicts.getByRole('button', { name: 'Subir' }).click();
  const queue = win.getByTestId('transfers-panel');
  await expect(queue).toBeVisible();
  await expect(queue.locator('p[title$="informe.pdf"]').first()).toBeVisible();
  await expect(queue.locator('[data-state="running"]').first()).toBeVisible();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/12x-files-transfers.png` });
  await expect(queue.locator('[data-state="succeeded"]')).toHaveCount(2, { timeout: 15_000 });
  await target.dblclick();
  await expect(win.getByTestId('entry-index (1).php')).toBeVisible();
  await expect(win.getByTestId('entry-informe.pdf')).toBeVisible();
});

test('files · versions in the backups: compare and restore with the wizard', async ({ page }) => {
  const win = await openExplorer(page);
  await win.getByTestId('entry-shop').dblclick();
  await win.getByRole('button', { name: 'Acciones de composer.json' }).click();
  await page.getByRole('menuitem', { name: 'Versiones en las copias' }).click();
  const dialog = page.getByRole('dialog', { name: 'Versiones en las copias · composer.json' });
  await expect(dialog.getByTestId('file-versions').getByRole('listitem').first()).toBeVisible();
  await page.screenshot({ path: `${OUT}/12x-files-versions.png` });
  await dialog.getByRole('button', { name: 'Comparar con la actual' }).first().click();
  // The dialog now compares the copy with the current file.
  await expect(page.getByTestId('file-diff')).toContainText('versión anterior');
  await page.getByRole('dialog', { name: /^composer\.json · copia de/ }).getByRole('button', { name: 'Restaurar esta versión…' }).click();
  await expect(page.getByTestId('files-window')).toHaveCount(0);
  await expect(page.getByRole('heading', { name: /Restaurar/ }).first()).toBeVisible();
});

test('files · the panel of a files task and ⌘K open the explorer', async ({ page }) => {
  await openSchematic(page);
  await page.locator('.react-flow__node[data-id="r:plan-www"]').click();
  await page.getByRole('complementary', { name: '/var/www' }).getByRole('button', { name: 'Explorar ficheros aquí' }).click();
  const win = page.getByTestId('files-window');
  await expect(win.getByTestId('entry-shop')).toBeVisible();
  await expect(win.getByRole('list', { name: 'Ruta' }).getByRole('button', { name: 'www' })).toHaveAttribute('aria-current', 'location');
  await page.keyboard.press('Escape');
  await expect(win).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+k');
  await page.keyboard.type('ficheros nas-media');
  await page.getByRole('option', { name: /Explorar ficheros de nas-media/ }).click();
  await expect(page.getByTestId('files-window').getByRole('heading', { name: 'Ficheros · nas-media' })).toBeVisible();
});
