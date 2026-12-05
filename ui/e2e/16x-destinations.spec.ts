/**
 * The destinations against the mock backend (SDD §6.11, §10.6, §14.3 "Destinos", §14.4): the fourth
 * column of the schematic (destination nodes, Mac → destination lines, the "copia" label,
 * hover both ways, deliveries with particles, a volume unplugged / plugged in again and the
 * ghost node of an unknown volume), the Destinos screen with its detail and wizard, the
 * Destinos step of the task wizard, a removable source with "Al conectarlo", the copies of
 * a version in the Registro and the reduced-motion and light variants. Reference captures in
 * docs/ui/screenshots/ (prefix 16x-).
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

const usbNode = (page: Page) => page.getByTestId('destination-node-dest-usb-azul');
const nasNode = (page: Page) => page.getByTestId('destination-node-dest-nas-oficina');

test('schematic · fourth column with destinations, lines and the ghost volume', async ({ page }) => {
  await open(page);
  await expect(usbNode(page)).toBeVisible();
  await expect(nasNode(page)).toBeVisible();
  await expect(page.getByTestId('ghost-volume-5E7F-0A21')).toBeVisible();
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/16x-schematic-destinations.png` });
});

test('schematic · hover lights a destination and its tasks, both ways', async ({ page }) => {
  await open(page);
  await expect(usbNode(page)).toBeVisible();
  const nasLine = page.locator('[data-delivery-line="dest-nas-oficina"]');
  const usbLine = page.locator('[data-delivery-line="dest-usb-azul"]');
  await expect(usbLine).toHaveAttribute('data-stroke-width', '2.25');
  // Hovering the pen drive: its line stays lit, the NAS line dims.
  await usbNode(page).hover();
  await expect(nasLine).toHaveCSS('opacity', '0.3');
  await expect(usbLine).toHaveCSS('opacity', '1');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/16x-schematic-hover-destination.png` });
  // Hovering crm (only Este Mac): both destination lines dim.
  await page.mouse.move(5, 500);
  await page.locator('.react-flow__node[data-id="s:srv-crm-db"]').hover({ position: { x: 60, y: 20 } });
  await expect(usbLine).toHaveCSS('opacity', '0.3');
  // Hovering shop (copies on both): both stay lit.
  await page.mouse.move(5, 500);
  await page.locator('.react-flow__node[data-id="r:plan-shop"]').hover();
  await expect(usbLine).toHaveCSS('opacity', '1');
  await expect(nasLine).toHaveCSS('opacity', '1');
});

test('schematic · delivering, unplugging and plugging a pen drive', async ({ page }) => {
  await open(page);
  await expect(usbNode(page)).toBeVisible();
  await expect(page.getByTestId('delivery-copy-label').first()).toBeVisible();
  // "Entregar ahora" from its detail: the line turns "copying" with particles.
  await usbNode(page).click();
  const detail = page.getByTestId('destination-detail');
  await expect(detail).toBeVisible();
  await detail.getByRole('button', { name: 'Entregar ahora' }).click();
  await page.keyboard.press('Escape');
  await expect(page.locator('[data-delivery-line="dest-usb-azul"]')).toHaveAttribute('data-line-state', 'copying');
  await expect(page.getByTestId('delivery-live')).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/16x-schematic-delivering.png` });
  // Unplugged: «Sin conexión», the node stays where it was.
  await page.evaluate(() => (window as unknown as { __arkaMockVolumes: { unplug: (u: string) => void } }).__arkaMockVolumes.unplug('1234-ABCD'));
  await expect(page.locator('[data-delivery-line="dest-usb-azul"]')).toHaveAttribute('data-line-state', 'offline', { timeout: 6_000 });
  await expect(usbNode(page)).toHaveAttribute('data-mounted', 'false');
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/16x-schematic-unplugged.png` });
  // Plugged in again: back to connected.
  await page.evaluate(() => (window as unknown as { __arkaMockVolumes: { plug: (u: string) => void } }).__arkaMockVolumes.plug('1234-ABCD'));
  await expect(usbNode(page)).toHaveAttribute('data-mounted', 'true', { timeout: 6_000 });
  await expect(page.locator('[data-delivery-line="dest-usb-azul"]')).not.toHaveAttribute('data-line-state', 'offline');
});

test('schematic · the ghost volume opens the wizard with it chosen', async ({ page }) => {
  await open(page);
  await page.getByTestId('ghost-volume-5E7F-0A21').click();
  const wizard = page.getByTestId('destination-wizard');
  await expect(wizard).toBeVisible();
  await expect(page.getByLabel('Nombre del destino')).toHaveValue('KINGSTON');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/16x-wizard-from-ghost.png` });
});

test('Destinos · grouped cards, detail and its actions', async ({ page }) => {
  await open(page, '/#/destinations');
  const screen = page.getByTestId('destinations-screen');
  await expect(screen).toBeVisible();
  for (const group of ['En este Mac', 'Discos y pendrives', 'Red', 'Nube']) {
    await expect(screen.getByRole('heading', { name: group })).toBeVisible();
  }
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/16x-destinations-screen.png` });
  await page.getByTestId('destination-card-dest-usb-azul').click();
  const detail = page.getByTestId('destination-detail');
  await expect(detail).toBeVisible();
  await expect(detail.getByTestId('destination-pending')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/16x-destination-detail.png` });
  // Probar: the handshake answers.
  await detail.getByRole('button', { name: 'Probar' }).click();
  // Eliminar asks; a destination in use cannot be removed.
  await detail.getByRole('button', { name: 'Eliminar' }).click();
  await page.getByRole('dialog', { name: '¿Eliminar Pendrive azul?' }).getByRole('button', { name: 'Eliminar' }).click();
  await expect(page.getByText(/una tarea usa ese destino/i).first()).toBeVisible();
});

test('Destinos · the wizard adds a pen drive', async ({ page }) => {
  await open(page, '/#/destinations');
  await page.getByRole('button', { name: 'Nuevo destino' }).click();
  const wizard = page.getByTestId('destination-wizard');
  await expect(wizard).toBeVisible();
  await wizard.getByRole('radio', { name: /KINGSTON/ }).click();
  await expect(wizard.getByTestId('fat32-warning')).toBeVisible();
  await page.screenshot({ path: `${OUT}/16x-wizard-1-type.png` });
  const footer = page.getByTestId('destination-wizard-footer');
  await footer.getByRole('button', { name: 'Siguiente' }).click();
  await expect(page.getByLabel('Nombre del destino')).toHaveValue('KINGSTON');
  await page.getByLabel('Nombre del destino').fill('Pendrive rojo');
  await wizard.getByRole('button', { name: 'Probar' }).click();
  await expect(wizard.getByTestId('destination-test-result')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/16x-wizard-2-location.png` });
  await footer.getByRole('button', { name: 'Siguiente' }).click();
  // Cifrado (captured in 21x-*): off by default, so it goes on without a password.
  await expect(wizard.getByTestId('encryption-form').getByRole('switch', { name: 'Cifrar las copias con contraseña' })).toHaveAttribute('aria-checked', 'false');
  await page.screenshot({ path: `${OUT}/16x-wizard-3-encryption.png` });
  await footer.getByRole('button', { name: 'Siguiente' }).click();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/16x-wizard-4-summary.png` });
  await footer.getByRole('button', { name: 'Añadir destino' }).click();
  await expect(page.getByText('Destino Pendrive rojo añadido')).toBeVisible();
  await expect(page.getByTestId('destination-detail')).toBeVisible();
});

test('Destinos · an SFTP server: confirm its fingerprint, then add it', async ({ page }) => {
  await open(page, '/#/destinations');
  await page.getByRole('button', { name: 'Nuevo destino' }).click();
  const wizard = page.getByTestId('destination-wizard');
  await wizard.getByRole('radio', { name: /Servidor SFTP/ }).click();
  const footer = page.getByTestId('destination-wizard-footer');
  await footer.getByRole('button', { name: 'Siguiente' }).click();
  await page.getByLabel('Nombre del destino').fill('Backup remoto');
  await page.getByLabel('Servidor', { exact: true }).fill('backup.example.net');
  await page.getByLabel('Usuario').fill('arka');
  await page.getByLabel('Contraseña').fill('secreto');
  await wizard.getByRole('button', { name: 'Probar' }).click();
  // TOFU like a server: the fingerprint is shown and must be confirmed.
  const tofu = page.getByRole('dialog', { name: /backup\.example\.net/ });
  await expect(tofu).toBeVisible();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/16x-wizard-sftp-fingerprint.png` });
  await page.keyboard.press('Escape');
  await footer.getByRole('button', { name: 'Siguiente' }).click();
  await expect(footer.getByRole('alert')).toContainText('Confirma la huella del servidor (Probar)');
  await wizard.getByTestId('destination-hostkey-review').click();
  await tofu.getByRole('button', { name: /Confiar|Confirmar/ }).click();
  await expect(wizard.getByTestId('destination-hostkey-trusted')).toBeVisible();
  await expect(wizard.getByTestId('destination-test-result')).toContainText('Conectado');
  await footer.getByRole('button', { name: 'Siguiente' }).click();
  await footer.getByRole('button', { name: 'Siguiente' }).click();
  await footer.getByRole('button', { name: 'Añadir destino' }).click();
  await expect(page.getByText('Destino Backup remoto añadido')).toBeVisible();
});

test('task wizard · Destinos step with a copy and its retention', async ({ page }) => {
  await open(page, '/#/tasks');
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = page.getByRole('dialog', { name: 'Nueva tarea' });
  const next = () => w.getByRole('button', { name: 'Siguiente' }).click();
  await w.getByRole('radio', { name: /api-02/ }).click();
  await next();
  await w.getByRole('checkbox', { name: 'Seleccionar api_test completa' }).click();
  await next();
  await next();
  await w.getByRole('radio', { name: /Básico/ }).click();
  await next();
  const step = w.getByTestId('step-destinations');
  await expect(step).toBeVisible();
  await expect(step.getByTestId('only-this-mac')).toBeVisible();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/16x-task-destinations-only-mac.png` });
  await step.getByRole('checkbox', { name: 'Pendrive azul' }).click();
  await step.getByLabel('Retención en este destino · Pendrive azul').selectOption('limited');
  await expect(step.getByTestId('only-this-mac')).toHaveCount(0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/16x-task-destinations.png` });
  await next();
  await next();
  await expect(w.getByText(/Este Mac \+ 1 copias|Este Mac/).first()).toBeVisible();
  await w.getByRole('button', { name: 'Crear', exact: true }).click();
  await expect(w).toHaveCount(0);
});

test('task wizard · removable source with «Al conectarlo»', async ({ page }) => {
  await open(page, '/?localServer=1#/tasks');
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = page.getByRole('dialog', { name: 'Nueva tarea' });
  const next = () => w.getByRole('button', { name: 'Siguiente' }).click();
  await w.getByRole('radio', { name: /Este Mac/ }).click();
  await next();
  await w.getByLabel('Carpeta que se copia').fill('/Volumes/FOTOS/Fotos');
  await expect(w.getByTestId('removable-source')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/16x-task-removable-source.png` });
  await next();
  await w.getByRole('radio', { name: 'Al conectarlo' }).click();
  await expect(w.getByTestId('when-connected-editor')).toBeVisible();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/16x-task-when-connected.png` });
  await next();
  await next();
  await next();
  await next();
  await w.getByRole('button', { name: 'Crear', exact: true }).click();
  await expect(w).toHaveCount(0);
  // The schematic: the source is not plugged in, it will copy when it is.
  await page.goto('/?localServer=1#/');
  await expect(page.getByTestId('source-absent')).toBeVisible();
  await expect(page.getByTestId('when-connected-badge')).toBeVisible();
});

test('Registro · the copies of a version and "Entregar ahora"', async ({ page }) => {
  await open(page, '/#/catalog');
  // Only shop and /var/www copy elsewhere; right after midnight the newest rows are other tasks.
  await page.getByPlaceholder('Buscar tarea, fichero o SHA-256…').fill('shop');
  // The search is debounced and refetches: clicking before the list settles expands a row that
  // then disappears, so wait until nothing but shop rows is left.
  await expect(page.locator('[data-version]').filter({ hasNotText: 'shop' })).toHaveCount(0);
  const row = page.locator('[data-version]').filter({ has: page.getByTestId('copies-strip') }).first();
  const copies = page.getByTestId('version-copies').first();
  // Retry the whole click: a refetch can still swap the row under the pointer on a slow runner.
  await expect(async () => {
    await row.click({ timeout: 2000 });
    await expect(copies).toBeVisible({ timeout: 2000 });
  }).toPass({ timeout: 20_000 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/16x-registry-copies.png` });
  const pending = copies.locator('[data-copy-state="pending"]').first();
  if ((await pending.count()) > 0) {
    await pending.getByRole('button', { name: 'Entregar ahora' }).click();
    await expect(page.getByText(/Entregando|se entregarán/).first()).toBeVisible();
  }
});

test('light theme and reduced motion', async ({ page }) => {
  await open(page, '/', 'light');
  await expect(usbNode(page)).toBeVisible();
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/16x-schematic-destinations-light.png` });
  await page.goto('/#/destinations');
  await expect(page.getByTestId('destinations-screen')).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/16x-destinations-screen-light.png` });
});

test('reduced motion · no particles, the state still says it', async ({ page }) => {
  await open(page, '/', 'dark', true);
  await expect(usbNode(page)).toBeVisible();
  await usbNode(page).click();
  await page.getByTestId('destination-detail').getByRole('button', { name: 'Entregar ahora' }).click();
  await page.keyboard.press('Escape');
  const line = page.locator('[data-delivery-line="dest-usb-azul"]');
  await expect(line).toHaveAttribute('data-line-state', 'copying');
  await expect(line.locator('[data-reduced-stripes]')).toHaveCount(1);
  await expect(line).toHaveAttribute('aria-label', /Pendrive azul/);
});
