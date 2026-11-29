/**
 * `.arkaignore` files in a files source (SDD §6.3.2, RF-65) against the mock backend: the
 * task wizard creates one from combined templates in the folder of its browser, validates the
 * rules live and the preview of the selection changes (what is excluded and the rule that did
 * it); the file explorer creates one with "Nuevo .arkaignore" and its editor underlines the
 * invalid rules and warns about a rule that excludes everything. Captures in
 * docs/ui/screenshots/ (prefix 20x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

const wizard = (page: Page) => page.getByRole('dialog', { name: 'Nueva tarea' });
const next = (page: Page) => wizard(page).getByRole('button', { name: 'Siguiente' }).click();

async function filesStep(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/#/tasks');
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /web-01/ }).click();
  await next(page);
  await w.getByRole('radio', { name: 'Ficheros' }).click();
  await w.getByRole('button', { name: 'Abrir var' }).click();
  await w.getByRole('button', { name: 'Abrir www' }).click();
  await w.getByRole('button', { name: 'Usar esta carpeta' }).click();
  return w;
}

test('wizard · create an .arkaignore from templates, validated live, and the preview changes', async ({ page }) => {
  const w = await filesStep(page);
  // Both options of the source, with their defaults.
  await expect(w.getByRole('switch', { name: 'Usar los .arkaignore del origen' })).toBeChecked();
  await expect(w.getByRole('switch', { name: 'Usar también los .gitignore' })).not.toBeChecked();
  // No ignore file yet: the preview says nothing about exclusions.
  await expect(w.getByText(/^Se copiarán/)).toBeVisible();
  await expect(w.getByTestId('ignore-summary')).toHaveCount(0);

  await w.getByRole('button', { name: 'Crear .arkaignore aquí' }).click();
  const dialog = page.getByRole('dialog', { name: '.arkaignore · /var/www' });
  const editor = dialog.getByTestId('ignore-editor');
  await expect(editor.getByTestId('ignore-checks')).toContainText('Todas las reglas son válidas');
  // Templates add up: each adds only its missing rules, and an added one is marked.
  await editor.getByRole('button', { name: 'Web / PHP' }).click();
  await editor.getByRole('button', { name: 'Sistema' }).click();
  await expect(editor.getByRole('button', { name: 'Web / PHP' })).toHaveAttribute('aria-pressed', 'true');
  await expect(editor.getByTestId('file-editor')).toContainText('vendor/');
  await expect(editor.getByTestId('file-editor')).toContainText('.DS_Store');
  await expect(editor.getByTestId('ignore-checks')).toContainText('8 reglas');

  // An invalid rule is pointed out with its line while typing; a catch-all rule too.
  await editor.getByTestId('file-editor').click();
  await page.keyboard.press('ControlOrMeta+End');
  await page.keyboard.type('\ntmp[');
  await expect(editor.getByTestId('ignore-issue')).toContainText('falta el «]» que cierra el «[»');
  await expect(editor.locator('.cm-ignore-invalid')).toHaveCount(1);
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/20x-wizard-ignore-editor.png` });
  // Fix it (the editor closed the bracket by itself).
  await page.keyboard.press('End');
  await page.keyboard.press('Shift+Home');
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Backspace');
  await expect(editor.getByTestId('ignore-issue')).toHaveCount(0);

  await editor.getByTestId('ignore-save').click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText('.arkaignore creado en /var/www')).toBeVisible();

  // The preview is recomputed: what is excluded, by which file and rule.
  const summary = w.getByTestId('ignore-summary');
  await expect(summary).toBeVisible();
  await expect(summary).toContainText('/var/www/.arkaignore');
  await expect(summary).toContainText('8 reglas');
  await expect(summary).toContainText(/carpetas? sin recorrer/);
  const why = w.getByTestId('ignore-why');
  await expect(why).toContainText('shop/vendor/');
  await expect(why).toContainText('.arkaignore:2 · vendor/');
  // The browser lists it now, and the button edits it.
  await expect(w.getByRole('button', { name: 'Editar .arkaignore' }).first()).toBeVisible();
  await why.scrollIntoViewIfNeeded();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/20x-wizard-ignore-preview.png` });

  // Editing again shows what was saved; turning the option off brings everything back.
  await w.getByRole('button', { name: 'Editar .arkaignore' }).first().click();
  const again = page.getByRole('dialog', { name: '.arkaignore · /var/www' });
  await expect(again.getByTestId('file-editor')).toContainText('vendor/');
  await again.getByRole('button', { name: 'Cancelar' }).click();
  await w.getByRole('switch', { name: 'Usar los .arkaignore del origen' }).click();
  await expect(w.getByTestId('ignore-summary')).toHaveCount(0);
});

test('wizard · a folder outside the root of the task is flagged', async ({ page }) => {
  const w = await filesStep(page);
  await w.getByRole('button', { name: 'Abrir shop' }).click();
  await w.getByRole('button', { name: 'Subir un nivel' }).click();
  await w.getByRole('button', { name: 'Subir un nivel' }).click();
  await w.getByRole('button', { name: 'Crear .arkaignore aquí' }).click();
  const dialog = page.getByRole('dialog', { name: '.arkaignore · /var' });
  await expect(dialog.getByTestId('ignore-outside')).toContainText('fuera de la raíz de la tarea (/var/www)');
  await dialog.getByRole('button', { name: 'Cancelar' }).click();
});

test('files · "Nuevo .arkaignore" and its editor check the rules live', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/');
  await expect(page.locator('.react-flow__node[data-id="s:srv-web-01"]')).toBeVisible();
  await page.waitForTimeout(600);
  await page.locator('.react-flow__node[data-id="s:srv-web-01"]').click({ position: { x: 40, y: 20 } });
  const panel = page.getByRole('complementary', { name: 'web-01' });
  await panel.getByRole('button', { name: 'Explorar ficheros' }).click();
  const win = page.getByTestId('files-window');
  await expect(win.getByTestId('entry-shop')).toBeVisible();

  // From the menu of a folder.
  await win.getByRole('button', { name: 'Acciones de shop' }).click();
  await page.getByRole('menuitem', { name: 'Nuevo .arkaignore' }).click();
  await expect(page.getByText('.arkaignore creado en /var/www/shop')).toBeVisible();
  const editor = win.getByTestId('file-editor');
  await expect(editor).toContainText('Lo que Arka no copia de esta carpeta');
  await expect(win.getByTestId('ignore-checks')).toContainText('Todas las reglas son válidas · 0 reglas');
  await editor.click();
  await page.keyboard.press('ControlOrMeta+End');
  await page.keyboard.type('storage/logs/\n*.tmp\nbad\\');
  await expect(win.getByTestId('ignore-issue')).toContainText('Línea 4: termina en una barra invertida');
  await page.keyboard.type('\n*');
  await expect(win.getByTestId('ignore-catchall')).toContainText('La línea 5 excluye todo');
  await expect(win.locator('.cm-ignore-catchall')).toHaveCount(1);
  // The toast of the creation goes away before the capture.
  await expect(page.getByText('.arkaignore creado en /var/www/shop')).toHaveCount(0, { timeout: 15_000 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/20x-files-ignore-editor.png` });
  // Remove the last two lines and save with ⌘S.
  for (let i = 0; i < 2; i++) {
    await page.keyboard.press('Shift+Home');
    await page.keyboard.press('Backspace');
    await page.keyboard.press('Backspace');
  }
  await expect(win.getByTestId('ignore-issue')).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+s');
  await expect(page.getByText('.arkaignore guardado')).toBeVisible();

  // It is a file of the folder now; the toolbar edits it.
  await win.getByTestId('entry-shop').dblclick();
  await expect(win.getByTestId('entry-.arkaignore')).toBeVisible();
  await expect(win.getByRole('button', { name: 'Editar .arkaignore' })).toBeVisible();
});

test('report · what the .arkaignore files left out of a version', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/#/catalog');
  await expect(page.locator('[data-version]').first()).toBeVisible();
  const bar = page.getByRole('toolbar', { name: 'Filtros' });
  await bar.getByRole('button', { name: /^Tarea/ }).click();
  await page.getByRole('menuitemcheckbox', { name: /^\/var\/www \(SFTP\)/ }).click();
  await page.keyboard.press('Escape');
  const row = page.locator('[data-version][data-status="available"]').filter({ hasText: '/var/www (SFTP)' }).first();
  await row.click();
  await page.getByRole('button', { name: 'Ver informe', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Informe · /var/www (SFTP)' });
  const exclusions = dialog.getByTestId('report-ignore');
  await expect(exclusions).toContainText('1240 ficheros (3,4 GB) excluidos por 1 fichero de exclusión y 3 carpetas sin recorrer');
  await expect(exclusions).toContainText('vendor/');
  await exclusions.scrollIntoViewIfNeeded();
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/20x-report-exclusions.png` });
});

test('edit · an existing files task changes its filters and ignore files, with the live preview', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/#/tasks');
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
  const openEdit = async () => {
    await page.getByRole('button', { name: 'Más acciones de /var/www (SFTP)' }).click();
    await page.getByRole('menuitem', { name: 'Editar' }).click();
    const edit = page.getByRole('dialog', { name: /Editar \/var\/www/ });
    await edit.getByRole('button', { name: /Recurso/ }).click();
    return edit;
  };
  let edit = await openEdit();
  // The folder is fixed; the current selection shows and can change.
  await expect(edit.getByTestId('locked-folder')).toBeVisible();
  await expect(edit.getByTestId('files-root')).toHaveAttribute('readonly', '');
  await expect(edit.getByRole('button', { name: 'Usar esta carpeta' })).toHaveCount(0);
  await expect(edit.getByRole('button', { name: 'Quitar shop/storage/cache/' })).toBeVisible();
  await expect(edit.getByText(/^Se copiarán/)).toBeVisible();
  const exclude = edit.getByLabel('Excluir');
  await exclude.fill('*.zip');
  await exclude.press('Enter');
  await edit.getByRole('switch', { name: 'Usar también los .gitignore' }).click();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/20x-edit-selection.png` });
  await edit.getByRole('button', { name: /Resumen/ }).click();
  await edit.getByRole('button', { name: 'Guardar cambios' }).click();
  await expect(edit).toHaveCount(0);

  // Saved: the next edit shows it.
  edit = await openEdit();
  await expect(edit.getByRole('button', { name: 'Quitar *.zip' })).toBeVisible();
  await expect(edit.getByRole('switch', { name: 'Usar también los .gitignore' })).toBeChecked();
});
