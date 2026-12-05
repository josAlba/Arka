/**
 * The server wizard (SDD §14.4) against the mock backend: a new server with SFTP (its fingerprint
 * confirmed in the flow) and MySQL through an SSH tunnel that reuses that SFTP access; a database
 * whose tunnel login becomes the SFTP access; and an access added to an existing server from its
 * card. Captures in docs/ui/screenshots/ (prefix 33x-), dark and light.
 */
import { expect, test, type Locator, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

async function open(page: Page, hash: string, theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(`/${hash}`);
}

const stepTitle = (wizard: Locator) => wizard.locator('[data-step-title]');

/** "Siguiente" (or another footer button) and the step it leads to. */
async function go(wizard: Locator, button: string, title: string | RegExp) {
  await wizard.getByRole('button', { name: button, exact: true }).click();
  await expect(stepTitle(wizard)).toHaveText(title);
}

async function newServer(page: Page, name: string, host: string) {
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const wizard = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await expect(stepTitle(wizard)).toHaveText('Crea el servidor');
  // The alias has the focus: type and go on with Enter.
  await page.keyboard.type(name);
  await wizard.getByLabel('Host', { exact: true }).fill(host);
  await wizard.getByLabel('Host', { exact: true }).press('Enter');
  await expect(stepTitle(wizard)).toHaveText('¿Qué quieres configurar?');
  return wizard;
}

for (const theme of ['dark', 'light'] as const) {
  test(`server wizard · server, SFTP and MySQL through the SFTP access (${theme})`, async ({ page }) => {
    const shot = (name: string) => page.screenshot({ path: `${OUT}/33x-server-wizard-${name}${theme === 'light' ? '-light' : ''}.png` });
    await open(page, '#/servers', theme);
    await page.getByRole('button', { name: 'Nuevo servidor' }).click();
    const wizard = page.getByRole('dialog', { name: 'Nuevo servidor' });
    await expect(stepTitle(wizard)).toHaveText('Crea el servidor');
    // Trying to go on empty says what to do.
    await wizard.getByRole('button', { name: 'Siguiente' }).click();
    await expect(wizard.getByRole('alert')).toHaveText('Ponle un alias al servidor para seguir.');
    // The first field with an error takes the focus.
    await expect(wizard.getByLabel('Alias', { exact: true })).toBeFocused();
    await page.keyboard.type('tienda-01');
    await wizard.getByLabel('Host', { exact: true }).fill('tienda01.example.com');
    await wizard.getByRole('radio', { name: 'Clientes' }).click();
    await page.waitForTimeout(400);
    await shot('server');

    await go(wizard, 'Siguiente', '¿Qué quieres configurar?');
    await page.waitForTimeout(600);
    await shot('kind');

    await wizard.getByRole('button', { name: /^SFTP \/ SSH/ }).click();
    await expect(stepTitle(wizard)).toHaveText('SFTP / SSH · Cómo entra Arka');
    await expect(wizard.getByLabel('Puerto', { exact: true })).toHaveValue('22');
    await wizard.getByLabel('Usuario', { exact: true }).fill('deploy');
    await page.waitForTimeout(300);
    await shot('sftp');
    await wizard.getByLabel('Usuario', { exact: true }).press('Enter');
    await expect(stepTitle(wizard)).toHaveText('SFTP / SSH · Saltar por un bastión');
    await go(wizard, 'Siguiente', 'SFTP / SSH · Prueba la conexión');

    // "Probar" confirms the fingerprint inside the flow.
    await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
    const tofu = page.getByRole('dialog', { name: 'Primera conexión con tienda01.example.com' });
    await expect(tofu).toBeVisible({ timeout: 5_000 });
    await page.waitForTimeout(400);
    await shot('tofu');
    await tofu.getByRole('button', { name: 'Confiar' }).click();
    await expect(tofu).toHaveCount(0);
    await expect(wizard.getByText('De confianza')).toBeVisible();
    await page.waitForTimeout(300);
    await shot('sftp-tested');
    await go(wizard, 'Guardar acceso', 'Accesos de tienda-01');

    // A second access: MySQL through the SSH of the server, reusing the SFTP access.
    await go(wizard, 'Añadir otro acceso', '¿Qué quieres configurar?');
    await wizard.getByRole('button', { name: /^MySQL \/ MariaDB/ }).click();
    await expect(stepTitle(wizard)).toHaveText('MySQL / MariaDB · Cómo llegar a la base de datos');
    await expect(wizard.getByRole('radio', { name: 'Este mismo servidor' })).toBeChecked();
    await go(wizard, 'Siguiente', 'MySQL / MariaDB · Inicio de sesión SSH');
    await expect(wizard.getByRole('switch', { name: 'Usar el acceso SFTP de este servidor' })).toBeChecked();
    await expect(wizard.getByLabel('Usuario SSH')).toHaveCount(0);
    await page.waitForTimeout(400);
    await shot('tunnel-reuse');
    await go(wizard, 'Siguiente', 'MySQL / MariaDB · Usuario de la base de datos');
    await wizard.getByLabel('Usuario', { exact: true }).fill('backup');
    await wizard.getByLabel('Contraseña', { exact: true }).fill('s3cret');
    await go(wizard, 'Siguiente', 'MySQL / MariaDB · Prueba la conexión');
    await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
    await expect(wizard.getByText('MySQL responde')).toBeVisible({ timeout: 5_000 });
    await page.waitForTimeout(400);
    await shot('mysql-tested');
    await go(wizard, 'Guardar acceso', 'Accesos de tienda-01');
    await expect(wizard.getByTestId('wizard-accesses').getByRole('listitem')).toHaveCount(2);
    await page.waitForTimeout(600);
    await shot('done');

    await wizard.getByRole('button', { name: 'Finalizar' }).click();
    await expect(wizard).toHaveCount(0);
    const card = page.getByRole('article', { name: /tienda-01/ });
    await expect(card).toBeVisible();
    await expect(card).toContainText('MySQL');
    await expect(card).toContainText('SFTP');
  });
}

test('server wizard · without SFTP, the SSH login of the tunnel becomes the SFTP access', async ({ page }) => {
  await open(page, '#/servers');
  const wizard = await newServer(page, 'pg-01', 'pg01.example.com');
  await wizard.getByRole('button', { name: /^PostgreSQL/ }).click();
  await wizard.getByRole('radio', { name: 'Este mismo servidor' }).click();
  await go(wizard, 'Siguiente', 'PostgreSQL · Inicio de sesión SSH');
  await expect(wizard.getByRole('switch', { name: 'Guardarlo también como acceso SFTP del servidor' })).toBeChecked();
  await wizard.getByLabel('Usuario SSH').fill('deploy');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/33x-server-wizard-tunnel-as-sftp.png` });
  await go(wizard, 'Siguiente', 'PostgreSQL · Usuario de la base de datos');
  await wizard.getByLabel('Usuario', { exact: true }).fill('backup');
  await wizard.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await go(wizard, 'Siguiente', 'PostgreSQL · Prueba la conexión');
  await go(wizard, 'Guardar sin probar', 'Accesos de pg-01');
  // Saved as two accesses: SFTP and PostgreSQL through it.
  const list = wizard.getByTestId('wizard-accesses');
  await expect(list.getByRole('listitem', { name: 'SFTP / SSH' })).toContainText('deploy@pg01.example.com:22');
  await expect(list.getByRole('listitem', { name: 'PostgreSQL' })).toContainText('túnel SSH por pg01.example.com');
});

test('server wizard · "Añadir acceso" on a server card opens the wizard at the choice', async ({ page }) => {
  await open(page, '#/servers');
  const card = page.getByRole('article', { name: /nas-media/ });
  await card.getByRole('button', { name: 'Añadir acceso' }).click();
  const wizard = page.getByRole('dialog', { name: 'Añadir acceso a nas-media' });
  await expect(stepTitle(wizard)).toHaveText('¿Qué quieres configurar?');
  // What the server has is marked, and SQLite is already possible through SFTP.
  await expect(wizard.getByRole('button', { name: /^SFTP \/ SSH.*Configurado/ })).toBeVisible();
  await expect(wizard.getByRole('button', { name: /^SQLite.*Disponible con SFTP/ })).toBeVisible();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/33x-server-wizard-add-access.png` });

  await wizard.getByRole('button', { name: /^FTP \/ FTPS/ }).click();
  await expect(stepTitle(wizard)).toHaveText('FTP / FTPS · Cómo entra Arka');
  // The user of SFTP is deduced.
  await expect(wizard.getByLabel('Usuario', { exact: true })).toHaveValue('arka');
  await wizard.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await go(wizard, 'Siguiente', 'FTP / FTPS · Cifrado de la conexión');
  await wizard.getByRole('radio', { name: 'FTPS implícito' }).click();
  await expect(wizard.getByText('Puerto: 990')).toBeVisible();
  await go(wizard, 'Siguiente', 'FTP / FTPS · Prueba la conexión');
  await go(wizard, 'Guardar sin probar', 'Accesos de nas-media');
  await wizard.getByRole('button', { name: 'Finalizar' }).click();
  await expect(wizard).toHaveCount(0);
  await expect(card).toContainText('FTP');
});

test('server wizard · closing with something typed asks first', async ({ page }) => {
  await open(page, '#/servers');
  const wizard = await newServer(page, 'temporal', 'temporal.lan');
  await wizard.getByRole('button', { name: 'Cerrar el asistente' }).click();
  const confirm = page.getByRole('dialog', { name: '¿Descartar los cambios?' });
  await expect(confirm).toBeVisible();
  await confirm.getByRole('button', { name: 'Cancelar' }).click();
  await expect(confirm).toHaveCount(0);
  await expect(stepTitle(wizard)).toHaveText('¿Qué quieres configurar?');
  await page.keyboard.press('Escape');
  await page.getByRole('dialog', { name: '¿Descartar los cambios?' }).getByRole('button', { name: 'Descartar' }).click();
  await expect(wizard).toHaveCount(0);
});
