/**
 * Destination encryption and speed against the mock backend (SDD §6.11.1, §14.3, §14.4, §16.1, §16.2): the
 * *Cifrado* step of the destination wizard with its recovery sheet and the padlock closing in
 * the summary; a version kept only in the encrypted (locked) pen drive asking for its password
 * when it is restored; "Recuperar desde mis copias" on a first start; and the speed of the
 * destinations (tier icons and tooltips, the thickness of the lines Mac → destination, the
 * recommendation of the task wizard). Reference captures in docs/ui/screenshots/ (prefix 21x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';
const PASSWORD = 'Tr3s-Tigres-Tristes-2026';
const MAC = '00000000-0000-7000-8000-000000000001';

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

test('encryption · the Cifrado step, the recovery sheet and the padlock of the summary', async ({ page }) => {
  await open(page, '/#/destinations');
  await page.getByRole('button', { name: 'Nuevo destino' }).first().click();
  const wizard = page.getByTestId('destination-wizard');
  const dialog = page.getByRole('dialog', { name: 'Nuevo destino' });
  await wizard.getByRole('radio', { name: /KINGSTON/ }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  // Cifrado: off by default, opt-in.
  const form = wizard.getByTestId('encryption-form');
  const toggle = form.getByRole('switch', { name: 'Cifrar las copias con contraseña' });
  await expect(toggle).toHaveAttribute('aria-checked', 'false');
  await toggle.click();
  await form.getByLabel('Contraseña', { exact: true }).fill('corta');
  await expect(form.getByTestId('strength-meter')).toHaveAttribute('data-strength', 'weak');
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(form.getByRole('alert')).toBeVisible();
  await form.getByLabel('Contraseña', { exact: true }).fill(PASSWORD);
  await form.getByLabel('Repite la contraseña').fill(PASSWORD);
  await expect(form.getByTestId('strength-meter')).toHaveAttribute('data-strength', 'strong');
  const sheet = form.getByTestId('recovery-sheet');
  await expect(sheet.getByTestId('recovery-words').locator('li')).toHaveCount(24);
  await expect(sheet).toContainText('age -d -i id.txt versión.zip.age');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/21x-encryption-step.png` });
  await sheet.screenshot({ path: `${OUT}/21x-recovery-sheet.png` });
  // Without confirming the sheet it does not go on.
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(form.getByText('Confirma que has guardado la clave de recuperación')).toBeVisible();
  await sheet.getByRole('checkbox', { name: 'He guardado la clave de recuperación' }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  // Resumen: the padlock closes.
  const summary = wizard.getByTestId('summary-encryption');
  await expect(summary).toHaveAttribute('data-encrypted', 'true');
  await expect(summary).toContainText('Cifrado con contraseña (age)');
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/21x-encryption-summary.png` });
  await dialog.getByRole('button', { name: 'Añadir destino' }).click();
  const detail = page.getByTestId('destination-detail');
  await expect(detail).toBeVisible();
  await expect(detail.getByTestId('destination-encryption')).toHaveAttribute('data-encrypted', 'true', { timeout: 10_000 });
  await expect(detail.getByTestId('encryption-lock-state')).toHaveAttribute('data-unlocked', 'true');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/21x-encryption-panel.png` });
});

test('encryption · a version only in the locked pen drive asks for its password to restore it', async ({ page }) => {
  await open(page);
  await page.waitForFunction(() => '__arkaMockCrypto' in window);
  const id = await page.evaluate(() => {
    const seam = (window as unknown as { __arkaMockCrypto: { loseDeliveredFromThisMac: (p: string) => string | null } }).__arkaMockCrypto;
    return seam.loseDeliveredFromThisMac('plan-www');
  });
  expect(id).not.toBeNull();
  // The log of /var/www, scrolled down to that version (the list is virtualised).
  await page.locator('.react-flow__node[data-id="r:plan-www"]').click();
  await page.getByRole('complementary', { name: '/var/www' }).getByRole('button', { name: 'Ver registro' }).click();
  await expect(page.locator('[data-version]').first()).toBeVisible();
  const row = page.locator(`[data-version="${id ?? ''}"]`);
  const scroller = page.getByTestId('versions-scroll');
  for (let i = 0; i < 40 && (await row.count()) === 0; i++) {
    await scroller.evaluate((el) => el.scrollBy(0, 500));
    await page.waitForTimeout(80);
  }
  await row.scrollIntoViewIfNeeded();
  await expect(row.getByTestId('version-encrypted')).toBeVisible();
  await row.hover();
  await row.getByRole('button', { name: 'Restaurar esta versión' }).click();
  const wizard = page.getByTestId('restore-wizard');
  await expect(wizard.getByRole('heading', { name: '¿Dónde se restaura?' })).toBeVisible();
  // To a folder of this computer: nothing to confirm.
  await wizard.getByRole('radio', { name: /carpeta de este/i }).first().click();
  await wizard.getByRole('textbox', { name: /Carpeta de este/ }).fill('/Users/ana/Restaurado');
  for (let i = 0; i < 2; i++) await wizard.getByRole('button', { name: 'Siguiente' }).click();
  const restore = wizard.getByRole('button', { name: 'Restaurar', exact: true });
  await expect(restore).toBeEnabled({ timeout: 10_000 });
  await restore.click();
  // Locked: the unlock dialog, a wrong password shakes it, the right one opens it.
  const unlock = page.getByTestId('unlock-dialog');
  await expect(unlock).toBeVisible();
  await unlock.getByTestId('unlock-secret').fill('no-es-esta');
  await page.getByTestId('unlock-submit').click();
  await expect(unlock.getByText('La contraseña no es correcta')).toBeVisible();
  await page.screenshot({ path: `${OUT}/21x-unlock-wrong.png` });
  await unlock.getByTestId('unlock-secret').fill(PASSWORD);
  await page.getByTestId('unlock-submit').click();
  await expect(unlock.getByTestId('lock-glyph')).toHaveAttribute('data-open', 'true');
  await page.screenshot({ path: `${OUT}/21x-unlock-open.png` });
  // The restore starts by itself once unlocked.
  await expect(page.getByTestId('restore-job')).toBeVisible({ timeout: 10_000 });
});

test('recovery · a first start recovers Arka from the encrypted pen drive', async ({ page }) => {
  await open(page, '/?empty=1&recovery=1');
  await page.getByTestId('empty-recovery').click();
  const wizard = page.getByTestId('recovery-wizard');
  await expect(wizard).toBeVisible();
  const source = wizard.locator('[data-testid^="recovery-source-volume"]');
  await expect(source).toContainText('KINGSTON');
  await expect(source).toContainText('Cifrado');
  await source.click();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/21x-recovery-sources.png` });
  await page.getByTestId('recovery-open').click();
  await expect(wizard).toHaveAttribute('data-step', 'unlock');
  await wizard.getByTestId('recovery-secret').fill(PASSWORD);
  await page.getByTestId('recovery-unlock').click();
  await expect(wizard).toHaveAttribute('data-step', 'preview');
  await expect(wizard.getByTestId('recovery-preview')).toContainText('Las contraseñas de los servidores vienen cifradas con las copias.');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/21x-recovery-preview.png` });
  await page.getByTestId('recovery-recover').click();
  await expect(wizard).toHaveAttribute('data-step', 'done', { timeout: 15_000 });
  await expect(wizard.getByTestId('recovery-done')).toContainText('Arka recuperada');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/21x-recovery-done.png` });
  await page.getByTestId('recovery-resume').click();
  await expect(wizard).toBeHidden();
  // The servers of the copies are in the schematic.
  await expect(page.locator('.react-flow__node[data-id^="s:"]').first()).toBeVisible({ timeout: 10_000 });
});

test('speed · tier icons, tooltips and the thickness of the lines Mac → destination', async ({ page }) => {
  await open(page);
  const mac = page.locator(`[data-delivery-line="${MAC}"]`);
  const usb = page.locator('[data-delivery-line="dest-usb-azul"]');
  const nas = page.locator('[data-delivery-line="dest-nas-oficina"]');
  await expect(usb).toHaveAttribute('data-stroke-width', '2.25');
  await expect(nas).toHaveAttribute('data-stroke-width', '1.25');
  if ((await mac.count()) > 0) await expect(mac).toHaveAttribute('data-stroke-width', '3.25');
  // Encrypted at rest: the badge on the node and the lock on the line.
  await expect(page.getByTestId('destination-node-dest-usb-azul').getByTestId('destination-lock-badge')).toBeVisible();
  await expect(page.getByTestId('kpi-encrypted')).toContainText('de 3 destinos cifrados');
  const turtle = page.getByTestId('destination-node-dest-nas-oficina').getByTestId('speed-tier');
  await expect(turtle).toHaveAttribute('data-tier', 'turtle');
  await expect(turtle).toHaveAttribute('aria-label', /^Tortuga · 3,4 MB\/s escribiendo/);
  await expect(async () => {
    await page.mouse.move(10, 10);
    await turtle.hover();
    await expect(page.getByRole('tooltip').first()).toContainText('Tortuga · 3,4 MB/s escribiendo', { timeout: 1_500 });
  }).toPass({ timeout: 10_000 });
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/21x-speed-schematic.png` });
  await open(page, '/#/destinations');
  const card = page.getByTestId('destination-card-dest-usb-azul');
  await expect(card.getByTestId('speed-tier')).toHaveAttribute('data-tier', 'normal');
  await expect(card).toContainText('Más lento de lo habitual');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/21x-speed-cards.png` });
});

test('speed · the task wizard recommends where to keep the copies', async ({ page }) => {
  await open(page, '/#/tasks');
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = page.getByRole('dialog', { name: 'Nueva tarea' });
  const next = () => w.getByRole('button', { name: 'Siguiente' }).click();
  await w.getByRole('radio', { name: /web-01/ }).click();
  await next();
  await w.getByRole('checkbox', { name: 'Seleccionar shop completa', exact: true }).click();
  await next();
  await next();
  await next();
  const step = w.getByTestId('step-destinations');
  await expect(step).toBeVisible();
  await expect(step.getByTestId('recommended-primary')).toBeVisible();
  await expect(step.getByTestId('recommended-offsite')).toBeVisible();
  await expect(step.getByTestId(`advice-${MAC}`).first()).toContainText('por copia aquí');
  // A turtle as primary: "mejor como copia".
  await step.getByRole('radio', { name: /NAS oficina/ }).click();
  await expect(step.getByTestId('primary-warning')).toContainText('mejor como copia');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/21x-task-recommendation.png` });
});
