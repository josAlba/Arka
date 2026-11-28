/**
 * Phase-2 connectors against the mock backend: a PostgreSQL server reached through an SSH
 * tunnel (its access test and the TOFU of the bastion), the FTP / FTPS editor (plain FTP
 * warning, certificate confirmation) and the transit locks of the schematic. Reference
 * captures in docs/ui/screenshots/ (prefix 7x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

async function open(page: Page, hash: string) {
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(`/${hash}`);
}

test('servers · PostgreSQL through an SSH tunnel, with its access test and the bastion TOFU', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const editor = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await editor.getByLabel('Nombre').fill('pg-interna');
  await editor.getByLabel('Host').fill('db.internal');
  await editor.getByRole('button', { name: /^PostgreSQL/ }).click();
  const pg = editor.getByRole('region', { name: 'PostgreSQL' });
  await expect(pg.getByLabel('Puerto', { exact: true })).toHaveValue('5432');
  await pg.getByLabel('Usuario', { exact: true }).fill('backup');
  await pg.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await pg.getByRole('switch', { name: 'Conectar a través de un túnel SSH' }).click();
  const tunnel = pg.getByRole('group', { name: 'Túnel SSH' });
  await tunnel.getByLabel('Bastión SSH').fill('bastion.example.com');
  await tunnel.getByLabel('Usuario SSH').fill('jump');
  await expect(tunnel.getByText('Huella del bastión sin confirmar todavía.')).toBeVisible();
  await page.waitForTimeout(600);
  await pg.scrollIntoViewIfNeeded();
  await page.screenshot({ path: `${OUT}/7x-servers-postgres-tunnel.png` });

  await pg.getByRole('button', { name: 'Probar acceso' }).click();
  const tofu = page.getByRole('dialog', { name: 'Primera conexión con el bastión bastion.example.com' });
  await expect(tofu).toBeVisible({ timeout: 6_000 });
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/7x-servers-tunnel-tofu.png` });
  await tofu.getByRole('button', { name: 'Confiar' }).click();
  await expect(tofu).toHaveCount(0);
  await expect(pg.getByText('PostgreSQL responde')).toBeVisible();
  await expect(pg.getByText(/PostgreSQL 16\.4 · pg_dump/)).toBeVisible();
  await expect(pg.getByText(/Huella del bastión de confianza/)).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/7x-servers-postgres-tunnel-ok.png` });

  await editor.getByRole('button', { name: 'Añadir servidor' }).click();
  await expect(editor).toHaveCount(0);
  const card = page.getByRole('article', { name: /pg-interna/ });
  await expect(card).toBeVisible({ timeout: 5_000 });
  await expect(card.getByText('por bastion.example.com', { exact: false })).toBeVisible();
});

test('servers · FTP without TLS warns, FTPS confirms its certificate', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const editor = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await editor.getByLabel('Nombre').fill('hosting');
  await editor.getByLabel('Host').fill('ftp.example.com');
  await editor.getByRole('button', { name: /^FTP/ }).click();
  const ftp = editor.getByRole('region', { name: 'FTP' });
  await ftp.getByLabel('Usuario', { exact: true }).fill('web');
  await ftp.getByLabel('Contraseña', { exact: true }).fill('s3cret');
  await ftp.getByRole('radio', { name: 'FTP sin cifrar' }).click();
  await expect(ftp.getByRole('note')).toContainText('Sin cifrar');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/7x-servers-ftp-plain.png` });

  await ftp.getByRole('radio', { name: 'FTPS implícito' }).click();
  await expect(ftp.getByLabel('Puerto', { exact: true })).toHaveValue('990');
  await ftp.getByRole('button', { name: 'Probar acceso' }).click();
  const cert = page.getByRole('dialog', { name: 'Certificado TLS de ftp.example.com' });
  await expect(cert).toBeVisible({ timeout: 6_000 });
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/7x-servers-ftps-certificate.png` });
  await cert.getByRole('button', { name: 'Confiar' }).click();
  await expect(ftp.getByText(/Certificado de confianza/)).toBeVisible();
});

test('schematic · transit locks (closed and open with an amber dot)', async ({ page }) => {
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
  await expect(page.getByRole('tooltip')).toContainText('Los datos viajan sin cifrar por la red');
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
