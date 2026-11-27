/**
 * The terminal (SDD §14.11) against the mock backend (a fake shell that echoes): the bottom
 * panel with tabs, opening from a Servers card, the server panel and ⌘K, typing, search,
 * font size, full screen, a lost connection with "Reconectar", the disabled buttons with
 * their reason, the light theme, and Ajustes → Monitorización de contenedores. Reference
 * captures in docs/ui/screenshots/ (prefix 13x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

async function open(page: Page, path: string, theme: 'dark' | 'light' = 'dark') {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

const panel = (page: Page) => page.getByRole('region', { name: 'Terminal' });
const screenText = (page: Page) => panel(page).locator('.xterm-rows');

async function typeLine(page: Page, line: string) {
  await page.keyboard.type(line, { delay: 8 });
  await page.keyboard.press('Enter');
}

async function openFromCard(page: Page, name: string) {
  await open(page, '/#/servers');
  await page.getByRole('button', { name: `Abrir terminal en ${name}` }).click();
  await expect(panel(page)).toBeVisible();
  await expect(screenText(page)).toContainText(`@${name}`);
}

test('servers card · a tab with a shell, commands, colours and search', async ({ page }) => {
  await openFromCard(page, 'web-01');
  const tab = panel(page).getByRole('tab', { name: /web-01/ });
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  await panel(page).getByTestId('terminal-host').click();
  await typeLine(page, 'cd /var/www/shop');
  await typeLine(page, 'ls');
  await expect(screenText(page)).toContainText('composer.json');
  await typeLine(page, 'git status');
  await expect(screenText(page)).toContainText('On branch main');
  await typeLine(page, 'colors');
  await expect(screenText(page)).toContainText('truecolor');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/13x-terminal-panel.png` });

  // ⌘F inside the terminal.
  await page.keyboard.press('Meta+f');
  const search = panel(page).getByRole('textbox', { name: 'Buscar en la terminal' });
  await expect(search).toBeFocused();
  await search.fill('config');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/13x-terminal-search.png` });
  await search.fill('nothing-like-this');
  await expect(panel(page).getByText('Sin resultados')).toBeVisible();
  await search.press('Escape');
  await expect(panel(page).getByRole('search')).toHaveCount(0);

  // Font size (⌘+ / buttons).
  await expect(panel(page).getByText('Tamaño de letra: 13 px')).toBeVisible();
  await panel(page).getByRole('button', { name: 'Letra más grande' }).click();
  await expect(panel(page).getByText('Tamaño de letra: 14 px')).toBeVisible();
  await panel(page).getByRole('button', { name: 'Letra más pequeña' }).click();
});

test('several tabs · ⌘K and the server panel, full screen and collapsed', async ({ page }) => {
  await openFromCard(page, 'web-01');
  // ⌘K → "Abrir terminal en nas-media".
  await page.keyboard.press('Meta+k');
  await page.getByPlaceholder(/Escribe una acción/).fill('terminal nas-media');
  await page.getByRole('option', { name: /Abrir terminal en nas-media/ }).click();
  await expect(panel(page).getByRole('tab')).toHaveCount(2);
  await expect(panel(page).getByRole('tab', { name: /nas-media/ })).toHaveAttribute('aria-selected', 'true');
  await expect(screenText(page)).toContainText('@nas-media');

  // The server panel of the schematic: "Abrir terminal".
  await page.goto('/#/schematic');
  await expect(page.locator('.react-flow__node[data-id="s:srv-web-01"]')).toBeVisible();
  await page.waitForTimeout(600);
  await page.locator('.react-flow__node[data-id="s:srv-web-01"]').click({ position: { x: 40, y: 20 } });
  const side = page.getByRole('complementary', { name: 'web-01' });
  await side.getByRole('button', { name: 'Abrir terminal' }).click();
  await expect(panel(page).getByRole('tab')).toHaveCount(3);
  await expect(screenText(page)).toContainText('@web-01');
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/13x-terminal-schematic.png` });

  await panel(page).getByRole('button', { name: 'Pantalla completa' }).click();
  await expect(panel(page)).toHaveAttribute('data-mode', 'full');
  await panel(page).getByTestId('terminal-host').click();
  await typeLine(page, 'uname');
  await expect(screenText(page)).toContainText('GNU/Linux');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/13x-terminal-fullscreen.png` });
  await panel(page).getByRole('button', { name: 'Salir de pantalla completa' }).click();
  await panel(page).getByRole('button', { name: 'Plegar la terminal' }).click();
  await expect(panel(page)).toHaveAttribute('data-mode', 'collapsed');
  await expect(panel(page).getByTestId('terminal-host')).toHaveCount(0);
  await panel(page).getByRole('button', { name: 'Desplegar la terminal' }).click();

  // Closing every tab hides the panel.
  for (let i = 0; i < 3; i++) await panel(page).getByRole('button', { name: /^Cerrar / }).first().click();
  await expect(panel(page)).toHaveCount(0);
});

test('a lost connection offers "Reconectar"; an exit ends the session', async ({ page }) => {
  await openFromCard(page, 'web-01');
  await panel(page).getByTestId('terminal-host').click();
  await typeLine(page, 'disconnect');
  const status = panel(page).getByRole('status');
  await expect(status).toContainText('Se perdió la conexión con web-01');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/13x-terminal-lost.png` });
  await status.getByRole('button', { name: 'Reconectar' }).click();
  await expect(panel(page).getByRole('status')).toHaveCount(0);
  await expect(screenText(page)).toContainText('reconectando');
  await panel(page).getByTestId('terminal-host').click();
  await typeLine(page, 'exit 3');
  await expect(panel(page).getByRole('status')).toContainText('Sesión terminada (código 3)');
});

test('servers without a shell · the button is off and says why', async ({ page }) => {
  await open(page, '/#/servers');
  const disabled = page.getByTestId('open-terminal-disabled').first();
  await expect(disabled).toBeVisible();
  await expect(disabled).toHaveAttribute('aria-label', /solo tiene accesos a bases de datos/);
  await disabled.hover();
  await expect(page.getByRole('tooltip')).toContainText('solo tiene accesos a bases de datos');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/13x-terminal-disabled.png` });
});

test('light theme', async ({ page }) => {
  await open(page, '/#/servers', 'light');
  await page.getByRole('button', { name: 'Abrir terminal en web-01' }).click();
  await expect(screenText(page)).toContainText('@web-01');
  await panel(page).getByTestId('terminal-host').click();
  await typeLine(page, 'ls -a');
  await typeLine(page, 'colors');
  await expect(screenText(page)).toContainText('truecolor');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/13x-terminal-light.png` });
});

test('settings · container monitoring: pause and the mode of each server', async ({ page }) => {
  await open(page, '/#/settings');
  const section = page.locator('#settings-containers');
  await page.getByRole('navigation', { name: 'Secciones de ajustes' }).getByRole('button', { name: 'Contenedores', exact: true }).click();
  await expect(section.getByRole('heading', { name: 'Monitorización de contenedores' })).toBeVisible();
  const web = section.getByTestId('monitoring-row-srv-web-01');
  await expect(web.getByRole('radio', { name: /Al mirar/ })).toHaveAttribute('aria-checked', 'true');
  await web.getByRole('radio', { name: /Siempre/ }).click();
  await expect(web.getByRole('radio', { name: /Siempre/ })).toHaveAttribute('aria-checked', 'true');
  await page.waitForTimeout(600);
  await section.screenshot({ path: `${OUT}/13x-settings-containers.png` });
  await section.getByRole('switch', { name: 'Pausar toda la monitorización' }).click();
  await expect(section.getByText(/ningún servidor se conecta a Docker/)).toBeVisible();
  await page.waitForTimeout(400);
  await section.screenshot({ path: `${OUT}/13x-settings-containers-paused.png` });
});
