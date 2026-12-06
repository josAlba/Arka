/**
 * The space watch and the notification centre against the mock backend (SDD §10.9, §10.10, §14.14): the bell and its dropdown,
 * the notification centre (tabs, search, resolve, mark read, clear resolved), the empty
 * state, the disk badge of a server, the "Espacio" section with "Comprobar ahora", the
 * global thresholds in Settings, the override in the server editor, the free-space warning
 * of the restore wizard and the light theme. Reference captures in docs/ui/screenshots/
 * (prefix 14x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

async function open(page: Page, path = '/', theme: 'dark' | 'light' = 'dark') {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

const bell = (page: Page) => page.getByTestId('alerts-bell');
const panel = (page: Page) => page.getByTestId('alerts-panel');

test('bell · unread badge, dropdown grouped by day, read after a moment', async ({ page }) => {
  await open(page);
  const badge = page.getByTestId('alerts-badge');
  await expect(badge).toBeVisible();
  await expect(badge).toHaveAttribute('data-tone', 'err');
  await expect(bell(page)).toHaveAccessibleName(/Notificaciones: \d+ sin leer/);
  await bell(page).click();
  await expect(panel(page)).toBeVisible();
  // The mock alerts are relative to "now": around midnight they fall in "Ayer".
  await expect(panel(page).getByRole('heading', { name: /^(Hoy|Ayer)$/ }).first()).toBeVisible();
  await expect(panel(page).getByText('crm-db sin conexión')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/14x-bell-dropdown.png` });
  // Open for a moment: what it lists is read and the badge goes.
  await expect(badge).toHaveCount(0, { timeout: 5_000 });
  // Escape closes it; ⌘⇧N opens it again.
  await page.keyboard.press('Escape');
  await expect(panel(page)).toHaveCount(0);
  await page.keyboard.press('Meta+Shift+N');
  await expect(panel(page)).toBeVisible();
  await page.getByTestId('alerts-view-all').click();
  await expect(page).toHaveURL(/#\/notifications$/);
  await expect(page.getByRole('heading', { name: 'Notificaciones', level: 1 })).toBeVisible();
  // ⌘K "Notificaciones" also leads here.
  await page.goto('/#/tasks');
  await page.keyboard.press('Meta+k');
  await page.getByRole('combobox').fill('Notificaciones');
  await page.getByRole('option', { name: 'Notificaciones' }).click();
  await expect(page.getByRole('heading', { name: 'Notificaciones', level: 1 })).toBeVisible();
});

test('centre · tabs, search, resolve, mark read and clear resolved', async ({ page }) => {
  await open(page, '/#/notifications');
  const list = page.getByTestId('alerts-list');
  await expect(list.getByText(/Copia fallida · crm/)).toBeVisible();
  // "Abiertas" by default: the resolved restart loop is not there.
  await expect(list.locator('[data-state="resolved"]')).toHaveCount(0);
  await expect(list.getByText(/4 veces desde/)).toBeVisible();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/14x-alerts-view.png` });
  await page.getByRole('tab', { name: 'Todas' }).click();
  await expect(list.locator('[data-state="resolved"]').first()).toBeVisible();
  await expect(list.getByText(/Se resolvió sola/).first()).toBeVisible();
  // Search.
  await page.getByTestId('alerts-search').fill('nas-media');
  await expect(list.locator('[data-testid^="alert-"][data-kind]')).toHaveCount(2);
  await page.getByTestId('alerts-search').fill('');
  // Filter by kind.
  await page.getByTestId('alerts-chip-kind').click();
  await page.getByRole('menuitemcheckbox', { name: 'Poco espacio' }).click();
  await page.keyboard.press('Escape');
  await expect(list.locator('[data-kind]').first()).toHaveAttribute('data-kind', 'lowSpace');
  await expect(list.locator('[data-kind]:not([data-kind="lowSpace"])')).toHaveCount(0);
  await page.getByRole('button', { name: 'Quitar filtros: Tipo' }).click();
  // Resolve one by hand.
  const host = list.locator('[data-kind="hostKeyChanged"]');
  await host.getByTestId('alert-action-resolve').click();
  await expect(page.getByText('Notificación resuelta')).toBeVisible();
  await expect(host).toHaveAttribute('data-state', 'resolved');
  // Mark everything read.
  await page.getByTestId('alerts-mark-all').click();
  await expect(list.locator('[data-read="false"]')).toHaveCount(0);
  await expect(page.getByTestId('alerts-badge')).toHaveCount(0);
  // Clear the resolved ones (open ones stay).
  await page.getByTestId('alerts-clear-resolved').click();
  await page.getByRole('dialog').getByRole('button', { name: 'Limpiar resueltas' }).click();
  await expect(page.getByText(/notificaciones resueltas|notificación resuelta/).first()).toBeVisible();
  await expect(list.locator('[data-state="resolved"]')).toHaveCount(0);
});

test('centre · empty: "Todo en orden"', async ({ page }) => {
  await open(page, '/?empty=1#/notifications');
  await expect(page.getByTestId('alerts-all-clear')).toBeVisible();
  await expect(page.getByText('Todo en orden')).toBeVisible();
  await expect(page.getByTestId('alerts-badge')).toHaveCount(0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/14x-alerts-empty.png` });
});

test('schematic · disk badge and the "Espacio" section with "Comprobar ahora"', async ({ page }) => {
  await open(page);
  const badge = page.getByTestId('space-badge-srv-web-01');
  await expect(badge).toBeVisible();
  await expect(badge).toHaveAttribute('data-level', 'critical');
  await expect(badge).toHaveText('2,6 %');
  await expect(badge).toHaveAccessibleName(/2,6 % libre · \/var\/www/);
  // Calm by default: an OK server has no badge.
  await expect(page.getByTestId('space-badge-srv-api-02')).toHaveCount(0);
  await expect(page.getByTestId('space-badge-srv-nas-media')).toHaveAttribute('data-level', 'low');
  const node = page.locator('.react-flow__node').filter({ has: badge });
  await page.waitForTimeout(400);
  await node.screenshot({ path: `${OUT}/14x-schematic-space-badge.png` });
  await badge.click();
  const section = page.getByTestId('panel-space');
  await expect(section).toBeVisible();
  await expect(section.getByTestId('space-path-/var/www')).toHaveAttribute('data-level', 'critical');
  await expect(section.getByText(/libres de 80 GB/).first()).toBeVisible();
  await section.getByTestId('space-check').click();
  await expect(page.getByText('Espacio medido')).toBeVisible();
  await section.scrollIntoViewIfNeeded();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/14x-panel-space.png` });
});

test('panel · a database-only server says why it cannot be measured', async ({ page }) => {
  await open(page);
  await page.locator('.react-flow__node').locator('[data-server-header] h2', { hasText: 'api-02' }).click();
  const section = page.getByTestId('panel-space');
  await expect(section).toBeVisible();
  await expect(section.getByTestId('space-unavailable')).toHaveText(/Solo hay acceso a la base de datos/);
});

test('settings · global thresholds', async ({ page }) => {
  await open(page, '/#/settings');
  await page.getByRole('navigation', { name: 'Secciones de ajustes' }).getByRole('button', { name: 'Espacio libre' }).click();
  const section = page.getByTestId('space-settings');
  await expect(section).toBeVisible();
  await section.getByRole('button', { name: 'Aumentar Aviso %' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'Guardado' })).toBeVisible({ timeout: 5_000 });
  await page.locator('#settings-space').evaluate((el) => el.scrollIntoView({ block: 'start' }));
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/14x-settings-space.png` });
  // Critical above warning: refused on the spot, nothing saved.
  for (let i = 0; i < 7; i++) await section.getByRole('button', { name: 'Aumentar Crítico %' }).click();
  await expect(section.getByRole('alert')).toHaveText('El umbral crítico no puede ser mayor que el de aviso.');
});

test('server editor · watch toggle and own thresholds', async ({ page }) => {
  await open(page, '/#/servers');
  await page.getByRole('button', { name: 'Acciones de web-01' }).click();
  await page.getByRole('menuitem', { name: 'Editar' }).click();
  const space = page.getByTestId('server-space');
  await space.scrollIntoViewIfNeeded();
  await expect(space).toBeVisible();
  await space.getByRole('switch', { name: 'Umbrales propios' }).click();
  await expect(space.getByTestId(/-low$/)).toBeVisible();
  await page.waitForTimeout(300);
  await space.screenshot({ path: `${OUT}/14x-server-editor-space.png` });
  await space.getByRole('switch', { name: 'Vigilar el espacio de este servidor' }).click();
  await expect(space.getByRole('switch', { name: 'Umbrales propios' })).toHaveCount(0);
});

test('restore wizard · the files do not fit where they are written', async ({ page }) => {
  await open(page, '/#/restore');
  const wizard = page.getByTestId('restore-wizard');
  await expect(wizard).toBeVisible();
  await wizard.getByRole('radio', { name: /web-01/ }).click();
  await wizard.getByRole('radio', { name: /Los ficheros/ }).click();
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  const warning = wizard.getByTestId('restore-space-warning');
  await expect(warning).toBeVisible({ timeout: 10_000 });
  await expect(warning).toContainText('quedan 2,1 GB en /var/www');
  await warning.scrollIntoViewIfNeeded();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/14x-restore-space-warning.png` });
});

test('light theme · the centre and the bell', async ({ page }) => {
  await open(page, '/#/notifications', 'light');
  await expect(page.getByTestId('alerts-list')).toBeVisible();
  await bell(page).click();
  await expect(panel(page)).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/14x-alerts-light.png` });
});
