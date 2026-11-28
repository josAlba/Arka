/**
 * Destination transfers and quotas against the mock backend (SDD §6.11.2, §6.11.3): the wizard
 * "Transferir a otro destino" from a destination panel and from ⌘K (Destino nuevo → Qué →
 * Resumen), the transfer running in the dock and in the schematic (both lines copying), the
 * tasks moved to the new destination; and the maximum space of a destination (the slider over
 * the disk bar, the preview, the confirmation when it frees copies, and the ring "used /
 * maximum" on the card and the node). Reference captures in docs/ui/screenshots/ (prefix 19x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

async function open(page: Page, path = '/', theme: 'dark' | 'light' = 'dark', reduced = false) {
  await page.setViewportSize({ width: 1600, height: 900 });
  if (reduced) await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

/** Este Mac, by its fixed id. */
const MAC = '00000000-0000-7000-8000-000000000001';

test('transfer · wizard from the panel: new destination, what, summary and the dock', async ({ page }) => {
  await open(page, '/#/destinations');
  await page.getByTestId(`destination-card-${MAC}`).click();
  const detail = page.getByTestId('destination-detail');
  await expect(detail).toBeVisible();
  await detail.getByTestId('destination-transfer').click();
  const wizard = page.getByTestId('transfer-wizard');
  await expect(wizard).toBeVisible();
  const dialog = page.getByRole('dialog', { name: 'Transferir Este Mac a otro destino' });
  // 1 · Destino nuevo: the pen drive and the NAS (disconnected) are offered.
  await expect(wizard.getByTestId('transfer-target-dest-usb-azul')).toBeVisible();
  await expect(wizard.getByTestId('transfer-target-dest-nas-oficina')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Siguiente' })).toBeDisabled();
  await wizard.getByTestId('transfer-target-dest-usb-azul').click();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/19x-transfer-1-target.png` });
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  // 2 · Qué: Mover (retargets by default), or Copiar.
  await expect(wizard.getByRole('radio', { name: 'Mover' })).toHaveAttribute('aria-checked', 'true');
  await expect(wizard.getByRole('switch', { name: 'Usar el destino nuevo en las tareas' })).toHaveAttribute('aria-checked', 'true');
  await expect(wizard.getByRole('switch', { name: 'Quitar el destino antiguo al terminar' })).toBeVisible();
  await wizard.getByRole('radio', { name: 'Copiar' }).click();
  await expect(wizard.getByRole('switch', { name: 'Quitar el destino antiguo al terminar' })).toHaveCount(0);
  await wizard.getByRole('radio', { name: 'Mover' }).click();
  // Every task does not fit in the pen drive: only some.
  await wizard.getByRole('radio', { name: 'Algunas' }).click();
  await wizard.getByRole('checkbox', { name: 'shop (MySQL)' }).click();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/19x-transfer-2-what.png` });
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  // 3 · Resumen: versions, time, space and what changes in each task.
  const summary = wizard.getByTestId('transfer-summary');
  await expect(summary.getByTestId('transfer-summary-versions')).toContainText(/versi(ón|ones)/);
  await expect(summary.getByTestId('transfer-plan-changes')).toContainText('Pendrive azul pasa a principal');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/19x-transfer-3-summary.png` });
  await page.getByTestId('transfer-start').click();
  await expect(wizard).toBeHidden();
  // Running: in the dock with its bar.
  const row = page.locator('[data-testid^="transfer-row-"]').first();
  await expect(row).toBeVisible();
  await expect(row.getByRole('progressbar')).toBeVisible();
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/19x-transfer-dock.png` });
  // Finished: the dock row goes away.
  await expect(row).toBeHidden({ timeout: 15_000 });
});

test('transfer · from ⌘K, the schematic draws the line copying', async ({ page }) => {
  await open(page);
  await expect(page.getByTestId('destination-node-dest-usb-azul')).toBeVisible();
  await page.keyboard.press('Meta+k');
  await page.getByRole('option', { name: 'Transferir Este Mac a otro destino…' }).click();
  const wizard = page.getByTestId('transfer-wizard');
  await expect(wizard).toBeVisible();
  const dialog = page.getByRole('dialog', { name: 'Transferir Este Mac a otro destino' });
  await wizard.getByTestId('transfer-target-dest-usb-azul').click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('radio', { name: 'Copiar' }).click();
  await wizard.getByRole('radio', { name: 'Algunas' }).click();
  await wizard.getByRole('checkbox', { name: 'shop (MySQL)' }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(wizard.getByTestId('transfer-summary-versions')).toBeVisible();
  await page.getByTestId('transfer-start').click();
  await expect(page.locator('[data-delivery-line="dest-usb-azul"]')).toHaveAttribute('data-line-state', 'copying');
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/19x-transfer-schematic.png` });
  await expect(page.locator('[data-testid^="transfer-row-"]')).toHaveCount(0, { timeout: 15_000 });
  await expect(page.locator('[data-delivery-line="dest-usb-azul"]')).not.toHaveAttribute('data-line-state', 'copying');
});

test('transfer · a disconnected destination cannot receive it', async ({ page }) => {
  await open(page, '/#/destinations');
  await page.getByTestId('destination-card-dest-usb-azul').click();
  await page.getByTestId('destination-detail').getByTestId('destination-transfer').click();
  const wizard = page.getByTestId('transfer-wizard');
  const dialog = page.getByRole('dialog', { name: 'Transferir Pendrive azul a otro destino' });
  await wizard.getByTestId('transfer-target-dest-nas-oficina').click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(wizard.getByText('NAS oficina no está conectado.')).toBeVisible();
  await expect(page.getByTestId('transfer-start')).toBeDisabled();
});

test('quota · slider, preview, confirmation and the ring on the card and the node', async ({ page }) => {
  await open(page, '/#/destinations');
  await page.getByTestId('destination-card-dest-usb-azul').click();
  const detail = page.getByTestId('destination-detail');
  await detail.getByTestId('destination-quota').click();
  const dialog = page.getByRole('dialog', { name: 'Espacio máximo de Pendrive azul' });
  const editor = dialog.getByTestId('quota-editor');
  await expect(editor).toBeVisible();
  await editor.getByRole('switch', { name: 'Limitar el espacio que usa Arka aquí' }).click();
  await expect(editor.getByTestId('quota-disk-bar')).toBeVisible();
  const slider = editor.getByRole('slider', { name: 'Espacio máximo' });
  await expect(slider).toBeVisible();
  // A generous limit: nothing is freed.
  await slider.fill('40');
  await expect(editor.getByTestId('quota-preview')).toContainText('Ahora usa');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/19x-quota-editor.png` });
  // Below what Arka uses: the preview says what would be freed and saving asks.
  await slider.fill('1');
  await expect(editor.getByTestId('quota-preview')).toContainText(/Se liberarían?/);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/19x-quota-lower.png` });
  await dialog.getByTestId('quota-save').click();
  const confirm = page.getByRole('dialog', { name: '¿Bajar el límite de Pendrive azul?' });
  await expect(confirm).toBeVisible();
  await page.screenshot({ path: `${OUT}/19x-quota-confirm.png` });
  await confirm.getByRole('button', { name: /Guardar/ }).click();
  await expect(confirm).toBeHidden();
  // The ring shows "used / maximum" on the card.
  await page.keyboard.press('Escape');
  const card = page.getByTestId('destination-card-dest-usb-azul');
  await expect(card).toContainText('/ 1 GB');
  await expect(card).toContainText('Espacio máximo lleno');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/19x-quota-card.png` });
  // And on the node of the schematic.
  await page.goto('/#/');
  await expect(page.getByTestId('destination-node-quota')).toBeVisible();
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/19x-quota-node.png` });
});

test('quota · stop and warn, and the editor in light with reduced motion', async ({ page }) => {
  await open(page, '/#/destinations', 'light', true);
  await page.getByTestId('destination-card-dest-usb-azul').click();
  await page.getByTestId('destination-detail').getByTestId('destination-quota').click();
  const dialog = page.getByRole('dialog', { name: 'Espacio máximo de Pendrive azul' });
  const editor = dialog.getByTestId('quota-editor');
  await editor.getByRole('switch', { name: 'Limitar el espacio que usa Arka aquí' }).click();
  await editor.getByRole('radio', { name: 'Dejar de guardar y avisarme' }).click();
  await editor.getByRole('slider', { name: 'Espacio máximo' }).fill('1');
  await expect(editor.getByTestId('quota-preview')).toContainText('no cabría');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/19x-quota-stop-light.png` });
});
