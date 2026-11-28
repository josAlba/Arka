/**
 * S3 and WebDAV destinations against the mock backend (SDD §6.11, §14.3, §14.4, RF-36): the
 * *Ubicación y acceso* step of the destination wizard for S3-compatible storage (Cloudflare R2 with its account
 * endpoint, MinIO with a custom endpoint and path-style, TLS required off this computer) and
 * for WebDAV; the schematic node with the cloud icon, the provider named in text and the
 * maximum-space ring; the Destinos screen with the Nube and Red groups. Reference captures in
 * docs/ui/screenshots/ (prefix 23x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

async function open(page: Page, path = '/', theme: 'dark' | 'light' = 'dark') {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

async function startWizard(page: Page, kind: RegExp) {
  await page.getByRole('button', { name: 'Nuevo destino' }).first().click();
  const wizard = page.getByTestId('destination-wizard');
  const dialog = page.getByRole('dialog', { name: 'Nuevo destino' });
  await wizard.getByRole('radio', { name: kind }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  return { wizard, dialog };
}

test('cloud · an R2 bucket with its account endpoint, tested, with a maximum space, on the schematic', async ({ page }) => {
  await open(page, '/#/destinations');
  const { wizard, dialog } = await startWizard(page, /Almacenamiento S3/);
  await wizard.getByLabel('Nombre del destino').fill('R2 · offsite');
  await wizard.getByTestId('s3-providers').getByRole('radio', { name: 'Cloudflare R2' }).click();
  // Without the account the endpoint cannot be built.
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(dialog.getByRole('alert')).toBeVisible();
  await wizard.getByLabel('ID de la cuenta').fill('8f3c2a1b');
  await expect(wizard.getByRole('textbox', { name: 'Endpoint' })).toHaveValue('https://8f3c2a1b.r2.cloudflarestorage.com');
  await expect(wizard.getByLabel('Región')).toHaveValue('auto');
  await wizard.getByLabel('Bucket', { exact: true }).fill('arka-offsite');
  await wizard.getByLabel('Access key ID').fill('AKR2EXAMPLE');
  await wizard.getByLabel('Secret access key').fill('r2-secret-example');
  await wizard.getByRole('button', { name: 'Probar' }).click();
  await expect(wizard.getByTestId('destination-test-result')).toContainText('Conectado');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/23x-wizard-r2.png` });
  // A wrong secret is refused (credentials, not "no connection").
  await wizard.getByLabel('Secret access key').fill('wrong');
  await wizard.getByRole('button', { name: 'Probar' }).click();
  await expect(wizard.getByTestId('destination-test-result')).toContainText('SignatureDoesNotMatch');
  await wizard.getByLabel('Secret access key').fill('r2-secret-example');
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  // Resumen: s3://bucket/prefix, Cloudflare R2, and "fix a maximum space".
  await expect(wizard).toContainText('s3://arka-offsite/arka');
  await expect(wizard).toContainText('Cloudflare R2');
  await expect(wizard.getByTestId('s3-quota-hint')).toBeVisible();
  const editor = wizard.getByTestId('quota-editor');
  await editor.getByRole('switch', { name: 'Limitar el espacio que usa Arka aquí' }).click();
  await editor.getByRole('spinbutton', { name: 'Espacio máximo en GB' }).fill('500');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/23x-wizard-r2-summary.png` });
  await dialog.getByRole('button', { name: 'Añadir destino' }).click();
  await expect(page.getByRole('dialog', { name: 'Nuevo destino' })).toBeHidden();

  // The Destinos screen: the Nube group with the cloud card.
  await page.keyboard.press('Escape');
  const cloudGroup = page.getByTestId('destination-group-cloud');
  await expect(cloudGroup).toContainText('R2 · offsite');
  await expect(cloudGroup).toContainText('Cloudflare R2');
  await expect(cloudGroup.locator('[data-icon="cloud"]').first()).toBeVisible();

  // The schematic: a fourth column node with the cloud icon, the provider and the ring.
  await page.goto('/#/');
  const node = page.locator('[data-testid^="destination-node-dest-"]').filter({ hasText: 'R2 · offsite' });
  await expect(node).toBeVisible();
  await expect(node).toContainText('Cloudflare R2');
  await expect(node.locator('[data-icon="cloud"]')).toBeVisible();
  await expect(node.getByTestId('destination-node-quota')).toContainText('500');
  await page.waitForTimeout(600);
  await node.screenshot({ path: `${OUT}/23x-schematic-cloud-node.png` });
  await page.screenshot({ path: `${OUT}/23x-schematic-cloud.png` });
});

test('cloud · MinIO needs its endpoint over TLS (or on this computer) and goes path-style', async ({ page }) => {
  await open(page, '/#/destinations', 'light');
  const { wizard, dialog } = await startWizard(page, /Almacenamiento S3/);
  await wizard.getByLabel('Nombre del destino').fill('MinIO · NAS');
  await wizard.getByTestId('s3-providers').getByRole('radio', { name: 'MinIO' }).click();
  await expect(wizard.getByRole('checkbox', { name: /estilo ruta/ })).toHaveAttribute('aria-checked', 'true');
  await wizard.getByRole('textbox', { name: 'Endpoint' }).fill('http://nas.lan:9000');
  await wizard.getByLabel('Bucket', { exact: true }).fill('copias.arka');
  await wizard.getByLabel('Access key ID').fill('arka');
  await wizard.getByLabel('Secret access key').fill('minio-secret');
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(dialog.getByRole('alert')).toContainText('https://');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/23x-wizard-minio-tls.png` });
  await wizard.getByRole('textbox', { name: 'Endpoint' }).fill('https://nas.lan:9000');
  await wizard.getByRole('button', { name: 'Probar' }).click();
  await expect(wizard.getByTestId('destination-test-result')).toContainText('Conectado');
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(wizard.getByRole('heading', { name: 'Cifrado' })).toBeVisible();
});

test('cloud · a WebDAV folder (Nextcloud) in the Red group', async ({ page }) => {
  await open(page, '/#/destinations');
  const { wizard, dialog } = await startWizard(page, /WebDAV/);
  await wizard.getByLabel('Nombre del destino').fill('Nextcloud casa');
  await wizard.getByLabel('URL de WebDAV').fill('https://nube.example.com/remote.php/dav/files/jose');
  await wizard.getByLabel('Usuario').fill('jose');
  await wizard.getByLabel('Contraseña (o contraseña de aplicación)').fill('app-password');
  await wizard.getByRole('button', { name: 'Probar' }).click();
  await expect(wizard.getByTestId('destination-test-result')).toContainText('Conectado');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/23x-wizard-webdav.png` });
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await dialog.getByRole('button', { name: 'Siguiente' }).click();
  await expect(wizard).toContainText('https://nube.example.com/remote.php/dav/files/jose/Arka');
  await dialog.getByRole('button', { name: 'Añadir destino' }).click();
  await expect(page.getByRole('dialog', { name: 'Nuevo destino' })).toBeHidden();
  await page.keyboard.press('Escape');
  const network = page.getByTestId('destination-group-network');
  await expect(network).toContainText('Nextcloud casa');
  await expect(network.locator('[data-icon="globe"]').first()).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/23x-destinations-cloud.png` });
});
