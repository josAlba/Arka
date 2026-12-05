/**
 * Phase-2 connectors against the mock backend: a PostgreSQL server reached through an SSH
 * tunnel (its access test and the TOFU of the bastion), the FTP / FTPS steps of the wizard (plain FTP
 * warning, certificate confirmation) and the transit locks of the schematic. Reference
 * captures in docs/ui/screenshots/ (prefix 7x-).
 */
import { expect, test, type Locator, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

async function open(page: Page, hash: string) {
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(`/${hash}`);
}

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

async function go(wizard: Locator, title: string) {
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await expect(wizard.locator('[data-step-title]')).toHaveText(title);
}

test('servers · PostgreSQL through an SSH tunnel, with its access test and the bastion TOFU', async ({ page }) => {
  await open(page, '#/servers');
  const wizard = await newServer(page, 'pg-interna', 'db.internal');
  await wizard.getByRole('button', { name: /^PostgreSQL/ }).click();
  // How to reach it: through another server (a bastion). A step appears: its SSH login.
  await wizard.getByRole('radio', { name: 'Otro servidor (bastión)' }).click();
  await wizard.getByLabel('Bastión SSH').fill('bastion.example.com');
  await expect(wizard.getByRole('navigation', { name: 'Pasos del asistente' }).getByRole('button', { name: /Inicio de sesión SSH/ })).toBeVisible();
  await go(wizard, 'PostgreSQL · Inicio de sesión SSH');
  await wizard.getByLabel('Usuario SSH').fill('jump');
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/7x-servers-postgres-tunnel.png` });

  // "Probar SSH" confirms the key of the tunnel before the database is tried.
  await wizard.getByRole('button', { name: 'Probar SSH' }).click();
  const tofu = page.getByRole('dialog', { name: 'Primera conexión SSH del túnel con bastion.example.com' });
  await expect(tofu).toBeVisible({ timeout: 6_000 });
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/7x-servers-tunnel-tofu.png` });
  await tofu.getByRole('button', { name: 'Confiar' }).click();
  await expect(tofu).toHaveCount(0);
  await expect(wizard.getByText(/Huella SSH de confianza/)).toBeVisible();

  await go(wizard, 'PostgreSQL · Usuario de la base de datos');
  await expect(wizard.getByLabel('Puerto', { exact: true })).toHaveValue('5432');
  await wizard.getByLabel('Usuario', { exact: true }).fill('backup');
  await wizard.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await go(wizard, 'PostgreSQL · Prueba la conexión');
  await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
  await expect(wizard.getByText('PostgreSQL responde')).toBeVisible({ timeout: 6_000 });
  await expect(wizard.getByText(/PostgreSQL 16\.4 · pg_dump/)).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/7x-servers-postgres-tunnel-ok.png` });

  await wizard.getByRole('button', { name: 'Guardar acceso' }).click();
  await wizard.getByRole('button', { name: 'Finalizar' }).click();
  await expect(wizard).toHaveCount(0);
  const card = page.getByRole('article', { name: /pg-interna/ });
  await expect(card).toBeVisible({ timeout: 5_000 });
  await expect(card.getByText('por bastion.example.com', { exact: false })).toBeVisible();
});

test('servers · MySQL through this same server, with the SFTP login', async ({ page }) => {
  await open(page, '#/servers');
  const wizard = await newServer(page, 'tienda', 'tienda.example.com');
  await wizard.getByRole('button', { name: /^SFTP \/ SSH/ }).click();
  await wizard.getByLabel('Usuario', { exact: true }).fill('deploy');
  await go(wizard, 'SFTP / SSH · Saltar por un bastión');
  await go(wizard, 'SFTP / SSH · Prueba la conexión');
  await wizard.getByRole('button', { name: 'Guardar sin probar' }).click();
  await wizard.getByRole('button', { name: 'Añadir otro acceso' }).click();
  await wizard.getByRole('button', { name: /^MySQL \/ MariaDB/ }).click();
  // By default: through the server with the SFTP login, the database on its 127.0.0.1.
  await expect(wizard.getByRole('radio', { name: 'Este mismo servidor' })).toBeChecked();
  await expect(wizard.getByLabel('Host de la base de datos visto desde el servidor')).toHaveAttribute('placeholder', '127.0.0.1');
  await go(wizard, 'MySQL / MariaDB · Inicio de sesión SSH');
  await expect(wizard.getByRole('switch', { name: 'Usar el acceso SFTP de este servidor' })).toBeChecked();
  await expect(wizard.getByLabel('Usuario SSH')).toHaveCount(0);
  // "Probar SSH" tests the SFTP access and confirms its key.
  await wizard.getByRole('button', { name: 'Probar SSH' }).click();
  const tofu = page.getByRole('dialog', { name: 'Primera conexión con tienda.example.com' });
  await expect(tofu).toBeVisible({ timeout: 6_000 });
  await tofu.getByRole('button', { name: 'Confiar' }).click();
  await expect(tofu).toHaveCount(0);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/7x-servers-mysql-same-server.png` });
  await go(wizard, 'MySQL / MariaDB · Usuario de la base de datos');
  await wizard.getByLabel('Usuario', { exact: true }).fill('backup');
  await wizard.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await go(wizard, 'MySQL / MariaDB · Prueba la conexión');
  await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
  await expect(wizard.getByText('MySQL responde')).toBeVisible({ timeout: 6_000 });
  await wizard.getByRole('button', { name: 'Guardar acceso' }).click();
  await wizard.getByRole('button', { name: 'Finalizar' }).click();
  await expect(wizard).toHaveCount(0);
  await expect(page.getByRole('article', { name: /tienda/ })).toBeVisible({ timeout: 5_000 });
});

test('servers · FTP without TLS warns, FTPS confirms its certificate', async ({ page }) => {
  await open(page, '#/servers');
  const wizard = await newServer(page, 'hosting', 'ftp.example.com');
  await wizard.getByRole('button', { name: /^FTP \/ FTPS/ }).click();
  await wizard.getByLabel('Usuario', { exact: true }).fill('web');
  await wizard.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await go(wizard, 'FTP / FTPS · Cifrado de la conexión');
  await wizard.getByRole('radio', { name: 'FTP sin cifrar' }).click();
  await expect(wizard.getByRole('note')).toContainText('Sin cifrar');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/7x-servers-ftp-plain.png` });

  await wizard.getByRole('radio', { name: 'FTPS implícito' }).click();
  await expect(wizard.getByText('Puerto: 990')).toBeVisible();
  await go(wizard, 'FTP / FTPS · Prueba la conexión');
  await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
  const cert = page.getByRole('dialog', { name: 'Certificado TLS de ftp.example.com' });
  await expect(cert).toBeVisible({ timeout: 6_000 });
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/7x-servers-ftps-certificate.png` });
  await cert.getByRole('button', { name: 'Confiar' }).click();
  await expect(cert).toHaveCount(0);
  await wizard.getByRole('button', { name: 'Atrás' }).click();
  await expect(wizard.getByText(/Certificado de confianza/)).toBeVisible();
});

test('schematic · transit locks (closed, and open with an amber dot also when TLS is only preferred)', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('arka.theme', 'dark');
    localStorage.removeItem('arka.schematic.positions');
    localStorage.removeItem('arka.schematic.collapsed');
  });
  await page.goto('/');
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  await page.waitForTimeout(3500);
  const closed = page.locator('[data-transit="encrypted"]');
  const open = page.locator('[data-transit="plain"]');
  await expect(closed.first()).toBeVisible();
  await expect(open.first()).toBeVisible();
  await page.screenshot({ path: `${OUT}/7x-schematic-transit.png` });

  await open.first().locator('[role="img"]').hover();
  // Clear text, or a database that may fall back to it (`preferred` without a pinned certificate).
  await expect(page.getByRole('tooltip')).toContainText(/Los datos (viajan|pueden viajar) sin cifrar/);
  await page.waitForTimeout(400);
  const box = await open.first().boundingBox();
  if (box) {
    await page.screenshot({
      path: `${OUT}/7x-schematic-transit-open.png`,
      clip: { x: Math.max(0, box.x - 260), y: Math.max(0, box.y - 140), width: 560, height: 260 },
    });
  }
  await page.mouse.move(5, 5);
  await closed.first().locator('[role="img"]').hover();
  await expect(page.getByRole('tooltip')).toContainText('Conexión cifrada');
  await page.waitForTimeout(400);
  const cbox = await closed.first().boundingBox();
  if (cbox) {
    await page.screenshot({
      path: `${OUT}/7x-schematic-transit-closed.png`,
      clip: { x: Math.max(0, cbox.x - 260), y: Math.max(0, cbox.y - 140), width: 560, height: 260 },
    });
  }
});
