/**
 * The Containers tab (SDD §14.8, ADR-010) against the mock backend: the schematic by server
 * with live metrics, the monitoring switch and "Activar", the side panel, the view by
 * groups with drag and drop, the rule editor with its live preview, the global pause, the
 * container badge of the schematic and the Docker access of the server wizard. Reference
 * captures in docs/ui/screenshots/ (prefix 9x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page, path: string, extra: Record<string, string> = {}, theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript(
    ([t, more]) => {
      localStorage.clear();
      localStorage.setItem('arka.theme', t);
      for (const [k, v] of Object.entries(more)) localStorage.setItem(k, v);
    },
    [theme, extra] as const,
  );
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto(path);
}

/** Zooms the canvas toward a node so the capture reads at product size (like the 4x captures). */
async function zoomToward(page: Page, testId: string, ticks = 4) {
  const box = await page.getByTestId(testId).boundingBox();
  if (!box) throw new Error(testId);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let i = 0; i < ticks; i++) {
    await page.mouse.wheel(0, -120);
    await page.waitForTimeout(60);
  }
  await page.mouse.move(8, 400);
  await page.waitForTimeout(500);
}

async function openTab(page: Page, view: 'servers' | 'groups' = 'servers', theme: 'dark' | 'light' = 'dark') {
  await open(page, '/?showcase=1#/containers', { 'arka.containers.view': view }, theme);
  await expect(page.getByTestId('containers-screen')).toBeVisible();
  await expect(page.getByTestId('container-shop-db')).toBeVisible();
  // Two samples of the live metrics and the entrance of the nodes.
  await page.waitForTimeout(4200);
}

test('by server · live metrics, statuses, monitoring modes and the reasons without data', async ({ page }) => {
  await openTab(page);
  const kpis = page.getByTestId('containers-kpis');
  await expect(kpis).toContainText('en marcha');
  await expect(page.getByTestId('container-shop-api')).toHaveAttribute('data-status', 'degraded');
  await expect(page.getByTestId('container-server-web-01')).toContainText('monitorizando');
  await expect(page.getByTestId('container-server-legacy')).toContainText('Docker no responde');
  await expect(page.getByTestId('container-server-nas-media')).toContainText('monitorización desactivada');
  // Live data: the CPU meter of a running container.
  await expect(page.getByTestId('container-shop-db').getByRole('meter').first()).toBeVisible();
  await zoomToward(page, 'container-server-web-01');
  await page.screenshot({ path: `${OUT}/9x-containers-servers.png` });

  // "Solo problemas" keeps the degraded and failed ones.
  await page.getByRole('button', { name: 'Solo problemas' }).click();
  await expect(page.getByTestId('container-shop-api')).toBeVisible();
  await expect(page.getByTestId('container-shop-db')).toHaveCount(0);
  await page.getByRole('button', { name: 'Solo problemas' }).click();

  // "Activar" turns monitoring on (OnDemand) for the server that had it off.
  await page.getByTestId('container-server-nas-media').getByRole('button', { name: 'Activar' }).click();
  await expect(page.getByText('Monitorización de nas-media: Al mirar')).toBeVisible();
  await expect(page.getByTestId('container-server-nas-media')).not.toContainText('monitorización desactivada');
});

test('by server · the light theme', async ({ page }) => {
  await openTab(page, 'servers', 'light');
  await zoomToward(page, 'container-server-api-02');
  await page.screenshot({ path: `${OUT}/9x-containers-servers-light.png` });
});

test('side panel · metrics, ports, mounts, labels and history; never the environment', async ({ page }) => {
  await openTab(page);
  await zoomToward(page, 'container-server-web-01');
  await page.getByTestId('container-shop-db').click();
  const panel = page.getByTestId('container-panel');
  await expect(panel).toBeVisible();
  await expect(panel).toContainText('Últimos 10 minutos');
  await expect(panel).toContainText('/var/lib/mysql');
  await expect(panel).toContainText('com.docker.compose.project');
  await expect(panel).toContainText('Las variables de entorno no se leen');
  await expect(panel).toContainText('Acciones');
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/9x-containers-panel.png` });
  await page.getByRole('button', { name: 'Cerrar' }).click();
  await expect(panel).toHaveCount(0);
});

test('by group · drag a container onto a group, the shadowing warning and the rule editor', async ({ page }) => {
  await openTab(page, 'groups');
  await expect(page.getByTestId('container-group-Tienda online')).toBeVisible();
  await expect(page.getByTestId('container-group-Sin grupo')).toBeVisible();
  await page.screenshot({ path: `${OUT}/9x-containers-groups-overview.png` });
  await zoomToward(page, 'container-group-Tienda online', 5);
  await page.screenshot({ path: `${OUT}/9x-containers-groups.png` });
  await page.getByRole('button', { name: 'Ver todo' }).click();
  await page.waitForTimeout(600);

  // traefik (Sin grupo) dropped onto "Observabilidad".
  const card = page.getByTestId('container-traefik');
  const target = page.getByTestId('container-group-Observabilidad');
  const from = await card.boundingBox();
  const to = await target.boundingBox();
  if (!from || !to) throw new Error('boxes');
  await page.mouse.move(from.x + 40, from.y + 12);
  await page.mouse.down();
  await page.mouse.move(from.x - 60, from.y + 40, { steps: 6 });
  await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 12 });
  await expect(target).toHaveAttribute('data-drop', 'over');
  await page.mouse.up();
  await expect(page.getByText('traefik movido a Observabilidad')).toBeVisible();

  // A new group with a pattern: the live preview says who enters and who stays out.
  await page.getByRole('button', { name: 'Nuevo grupo', exact: true }).first().click();
  const editor = page.getByTestId('container-group-editor');
  await editor.getByLabel('Nombre', { exact: true }).fill('API');
  await editor.getByRole('button', { name: 'Añadir patrón' }).click();
  await editor.getByLabel('Nombre (glob)').fill('api-*');
  const preview = page.getByTestId('membership-preview');
  await expect(preview).toContainText('api-app');
  await expect(preview).toContainText('Los retiene un grupo anterior');
  await page.waitForTimeout(400);
  await page.getByRole('dialog').screenshot({ path: `${OUT}/9x-containers-group-editor.png` });
  await page.getByRole('button', { name: 'Crear grupo' }).click();
  await expect(page.getByTestId('container-group-API')).toBeVisible();
});

test('the global pause cuts every connection and says so', async ({ page }) => {
  await openTab(page);
  await zoomToward(page, 'container-server-web-01');
  await page.getByRole('button', { name: 'Pausar la monitorización' }).click();
  const banner = page.getByTestId('containers-paused');
  await expect(banner).toBeVisible();
  await expect(page.getByTestId('container-server-web-01')).toContainText('monitorización pausada');
  await expect(page.getByTestId('container-shop-db')).toHaveAttribute('data-status', 'noData');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/9x-containers-paused.png` });
  await banner.getByRole('button', { name: 'Reanudar' }).click();
  await expect(banner).toHaveCount(0);
});

test('schematic · the container badge opens the tab on its server', async ({ page }) => {
  await open(page, '/');
  const node = page.locator('.react-flow__node[data-id="s:srv-web-01"]');
  await expect(node).toBeVisible();
  const badge = page.getByTestId('container-badge-web-01');
  await expect(badge).toHaveText('3/5');
  await page.waitForTimeout(2500);
  const box = await node.boundingBox();
  if (!box) throw new Error('node');
  await page.screenshot({ path: `${OUT}/9x-schematic-container-badge.png`, clip: { x: box.x - 24, y: box.y - 24, width: Math.min(box.width + 48, 900), height: box.height + 48 } });
  await badge.click();
  await expect(page.getByTestId('containers-screen')).toBeVisible();
  await expect(page.getByRole('navigation', { name: 'Secciones' }).getByRole('button', { name: 'Servidores' })).toHaveAttribute('aria-current', 'page');
});

test('servers · the Docker access: root warning, SFTP credentials and monitoring mode', async ({ page }) => {
  await open(page, '/#/servers');
  await page.getByRole('article', { name: /web-01/ }).getByRole('button', { name: 'Añadir acceso' }).click();
  const wizard = page.getByRole('dialog', { name: 'Añadir acceso a web-01' });
  // Docker is configured: its card opens its steps, filled in.
  await wizard.getByRole('button', { name: /^Docker.*Configurado/ }).click();
  const section = wizard.getByTestId('docker-fields');
  await expect(section).toBeVisible();
  await expect(section.getByRole('note')).toContainText('root');
  await expect(section.getByRole('radio', { name: 'Credenciales SFTP' })).toHaveAttribute('aria-checked', 'true');
  await section.getByRole('radio', { name: 'Siempre' }).click();
  await page.waitForTimeout(400);
  await section.screenshot({ path: `${OUT}/9x-servers-docker-access.png` });
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: 'Probar', exact: true }).click();
  await expect(wizard).toContainText('Docker 27.3.1');
});
