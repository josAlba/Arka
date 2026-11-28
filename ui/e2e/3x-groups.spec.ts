/**
 * Server groups (SDD §6.10, §14.3–14.4) against the mock backend (Producción, Clientes
 * and a server without a group): the flows and the reference captures in
 * docs/ui/screenshots/ (prefix 3x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page, hash = '', theme: 'dark' | 'light' = 'dark', extra: Record<string, string> = {}) {
  await page.addInitScript(
    ([t, more]) => {
      localStorage.clear();
      localStorage.setItem('arka.theme', t);
      for (const [k, v] of Object.entries(more)) localStorage.setItem(k, v);
    },
    [theme, extra] as const,
  );
  await page.goto(`/${hash}`);
}

async function openSchematic(page: Page, theme: 'dark' | 'light' = 'dark', extra: Record<string, string> = {}) {
  await open(page, '', theme, extra);
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  await expect(page.locator('.react-flow__node[data-id="g:grp-produccion"]')).toBeVisible();
  // Let the entrance (spring + draw) settle and the live copy move.
  await page.waitForTimeout(3200);
}

/** Zooms the view toward the containers so the captures read at product size. */
async function zoomTo(page: Page, steps: number, x = 0.36, y = 0.5) {
  const box = await page.locator('.react-flow').boundingBox();
  if (!box) return;
  await page.mouse.move(box.x + box.width * x, box.y + box.height * y);
  for (let i = 0; i < steps; i++) {
    await page.keyboard.down('Control');
    await page.mouse.wheel(0, -100);
    await page.keyboard.up('Control');
    await page.waitForTimeout(40);
  }
  await page.waitForTimeout(500);
}

test('schematic · groups as containers with header, counts, state and chips', async ({ page }) => {
  await openSchematic(page);
  const prod = page.locator('.react-flow__node[data-id="g:grp-produccion"]');
  await expect(prod.getByRole('heading', { name: 'Producción' })).toBeVisible();
  await expect(prod.getByText('2 servidores · 3 tareas')).toBeVisible();
  await expect(page.locator('.react-flow__node[data-id="g:ungrouped"]').getByRole('heading', { name: 'Sin grupo' })).toBeVisible();
  await expect(page.getByRole('toolbar', { name: 'Grupos visibles en el esquema' })).toBeVisible();
  await page.screenshot({ path: `${OUT}/3x-schematic-groups.png` });
});

test('schematic · a folded group is one node with one aggregated line (copy in progress)', async ({ page }) => {
  await openSchematic(page);
  await page.getByRole('button', { name: 'Plegar el grupo Producción' }).click();
  await expect(page.locator('.react-flow__node[data-id="gf:grp-produccion"]')).toBeVisible();
  await expect(page.locator('.react-flow__node[data-id="s:srv-web-01"]')).toHaveCount(0);
  await expect(page.locator('.react-flow__edge[data-id="ga:grp-produccion"]')).toHaveCount(1);
  await page.getByRole('button', { name: 'Ver todo' }).click();
  await page.waitForTimeout(1600);
  await page.screenshot({ path: `${OUT}/3x-schematic-group-folded.png` });

  // Unfold again: the servers come back.
  await page.getByRole('button', { name: 'Desplegar el grupo Producción' }).click();
  await expect(page.locator('.react-flow__node[data-id="s:srv-web-01"]')).toBeVisible();
});

test('schematic · light theme with a folded group', async ({ page }) => {
  await openSchematic(page, 'light', { 'arka.schematic.groups.collapsed': JSON.stringify({ 'grp-clientes': true }) });
  await expect(page.locator('.react-flow__node[data-id="gf:grp-clientes"]')).toBeVisible();
  await page.screenshot({ path: `${OUT}/3x-schematic-groups-light.png` });
});

test('schematic · dragging a server to another group moves it', async ({ page }) => {
  await openSchematic(page);
  await zoomTo(page, 3, 0.3, 0.78);
  const server = await page.locator('.react-flow__node[data-id="s:srv-api-02"]').boundingBox();
  const target = await page.locator('.react-flow__node[data-id="g:grp-clientes"]').boundingBox();
  expect(server && target).toBeTruthy();
  if (!server || !target) return;
  const from = { x: server.x + 60, y: server.y + 24 };
  const to = { x: target.x + target.width * 0.42, y: target.y + target.height * 0.62 };
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  for (let i = 1; i <= 24; i++) {
    await page.mouse.move(from.x + ((to.x - from.x) * i) / 24, from.y + ((to.y - from.y) * i) / 24);
    await page.waitForTimeout(16);
  }
  await page.waitForTimeout(400);
  await expect(page.locator('.react-flow__node[data-id="g:grp-clientes"]').getByText('Suelta para mover aquí')).toBeVisible();
  await page.screenshot({ path: `${OUT}/3x-schematic-drag.png` });
  await page.mouse.up();
  await expect(page.getByText('api-02 movido a Clientes')).toBeVisible();
  await expect(page.locator('.react-flow__node[data-id="g:grp-clientes"]').getByText('3 servidores · 3 tareas')).toBeVisible();
});

test('schematic · the chips hide a group (view filter)', async ({ page }) => {
  await openSchematic(page);
  await page.getByRole('button', { name: 'Ocultar Clientes' }).click();
  await expect(page.locator('.react-flow__node[data-id="g:grp-clientes"]')).toHaveCount(0);
  await expect(page.locator('.react-flow__node[data-id="s:srv-crm-db"]')).toHaveCount(0);
  await page.getByRole('button', { name: 'Todos' }).click();
  await expect(page.locator('.react-flow__node[data-id="g:grp-clientes"]')).toBeVisible();
});

test('servers · sections by group, move with the menu and drag and drop', async ({ page }) => {
  await open(page, '#/servers');
  await expect(page.getByRole('region', { name: 'Producción' })).toBeVisible();
  await expect(page.getByRole('region', { name: 'Clientes' })).toBeVisible();
  await expect(page.getByRole('region', { name: 'Sin grupo' })).toBeVisible();
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/3x-servers-groups.png` });

  // Drag the legacy card into Producción.
  const legacy = page.getByRole('article', { name: /legacy/ });
  // The card sits low (under the run dock) and Producción far above it: dragTo would scroll the
  // target into view after pressing, so the drag would start on another card. Bring the card
  // above the dock (the list keeps scroll padding for it), then drag by hand to the visible
  // bottom edge of Producción.
  const production = page.getByRole('region', { name: 'Producción' });
  await legacy.evaluate((el) => el.scrollIntoView({ block: 'end' }));
  const from = await legacy.boundingBox();
  const to = await production.boundingBox();
  if (!from || !to) throw new Error('boxes');
  await page.mouse.move(from.x + from.width / 2, from.y + 40);
  await page.mouse.down();
  await page.mouse.move(from.x + from.width / 2, from.y + 10, { steps: 4 });
  await page.mouse.move(to.x + to.width / 2, to.y + to.height - 14, { steps: 12 });
  await page.mouse.up();
  await expect(page.getByText('legacy movido a Producción')).toBeVisible();
  await expect(page.getByRole('region', { name: 'Producción' }).getByRole('article', { name: /legacy/ })).toBeVisible();
});

test('servers · manage groups: create, appearance, reorder and delete with confirmation', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Gestionar grupos' }).click();
  const dialog = page.getByRole('dialog', { name: 'Grupos de servidores' });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('Nombre del grupo nuevo').fill('Staging');
  await dialog.getByRole('button', { name: 'Añadir' }).click();
  await expect(page.getByText('Grupo Staging creado')).toBeVisible();
  await expect(dialog.getByLabel('Nombre de Staging')).toBeVisible();
  // Its appearance opens on top and returns to the list.
  await dialog.getByRole('button', { name: 'Apariencia de Staging' }).click();
  const look = page.getByRole('dialog', { name: 'Apariencia de Staging' });
  await look.getByRole('radio', { name: 'Celeste' }).click();
  await look.getByRole('button', { name: 'Guardar' }).click();
  await expect(page.getByText('Apariencia de Staging guardada')).toBeVisible();
  await expect(dialog).toBeVisible();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/3x-groups-manage.png` });

  // Move Staging up with the keyboard alternative.
  await dialog.getByRole('button', { name: 'Subir Staging' }).click();
  await expect(dialog.getByRole('textbox').nth(1)).toHaveValue('Staging');

  await dialog.getByRole('button', { name: 'Borrar Clientes' }).click();
  const confirm = page.getByRole('dialog', { name: '¿Borrar el grupo Clientes?' });
  await expect(confirm.getByText('Sus 2 servidores pasarán a «Sin grupo»')).toBeVisible();
  await page.screenshot({ path: `${OUT}/3x-groups-delete.png` });
  await confirm.getByRole('button', { name: 'Borrar grupo' }).click();
  await expect(page.getByText('Grupo Clientes borrado')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('region', { name: 'Clientes' })).toHaveCount(0);
  await expect(page.getByRole('region', { name: 'Sin grupo' }).getByRole('article', { name: /crm-db/ })).toBeVisible();
});

test('servers · the editor picks the group', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Acciones de legacy' }).click();
  await page.getByRole('menuitem', { name: 'Editar' }).click();
  const editor = page.getByRole('dialog', { name: 'Editar legacy' });
  await expect(editor.getByRole('radiogroup', { name: 'Grupo' })).toBeVisible();
  await editor.getByRole('radio', { name: 'Clientes' }).click();
  await page.screenshot({ path: `${OUT}/3x-servers-editor-group.png` });
});

test('tasks · filter and group by server group', async ({ page }) => {
  await open(page, '#/tasks', 'dark');
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
  await page.getByRole('button', { name: 'Agrupar por grupo' }).click();
  await expect(page.getByRole('region', { name: /Producción/ })).toBeVisible();
  await expect(page.getByRole('region', { name: /Sin grupo/ })).toBeVisible();
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/3x-tasks-grouped.png` });
  await page.getByRole('group', { name: 'Grupo' }).getByRole('button', { name: 'Clientes' }).click();
  await expect(page.getByRole('region', { name: /Producción/ })).toHaveCount(0);
  await expect(page.getByRole('region', { name: /Clientes/ })).toBeVisible();
});

test('palette · group actions', async ({ page }) => {
  await openSchematic(page);
  await page.keyboard.press('ControlOrMeta+k');
  await page.keyboard.type('grupo');
  await expect(page.getByRole('option', { name: 'Ir al grupo Producción' })).toBeVisible();
  await expect(page.getByRole('option', { name: 'Copiar grupo Clientes ahora' })).toBeVisible();
  await expect(page.getByRole('option', { name: 'Nuevo grupo' })).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/3x-palette-groups.png` });
});
