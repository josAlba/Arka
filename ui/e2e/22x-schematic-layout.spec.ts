/**
 * Personal layout of the schematic (SDD §14.3 "Disposición personal", RF-62) against the mock
 * backend: what the user drags (also inside a group) and the framing survive a reload;
 * "Restablecer" only shows once the layout was touched, glides everything home and offers
 * "Deshacer". Reference captures in docs/ui/screenshots/ (prefix 22x-).
 */
import { expect, test, type Locator, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

/** Clean storage on the first load of the test only: a reload keeps the mock's database. */
async function open(page: Page, theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript((t) => {
    if (!sessionStorage.getItem('e2e.fresh')) {
      localStorage.clear();
      sessionStorage.setItem('e2e.fresh', '1');
    }
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto('/');
  await settle(page);
}

async function settle(page: Page) {
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  await expect(page.locator('.react-flow__node[data-id="g:grp-produccion"]')).toBeVisible();
  await page.waitForTimeout(2600);
}

/** The flow position of a node (React Flow writes it as a translate). */
async function flowPosition(node: Locator): Promise<{ x: number; y: number }> {
  const transform = await node.evaluate((el) => (el as HTMLElement).style.transform);
  const m = /translate\(([-\d.]+)px,\s*([-\d.]+)px\)/.exec(transform);
  if (!m) throw new Error(`no translate in ${transform}`);
  return { x: Number(m[1]), y: Number(m[2]) };
}

/** A container's width in flow units, whatever the zoom of the framing. */
async function flowWidth(node: Locator): Promise<number> {
  return node.evaluate((el) => parseFloat((el as HTMLElement).style.width));
}

async function viewportTransform(page: Page): Promise<string> {
  return page.locator('.react-flow__viewport').evaluate((el) => (el as HTMLElement).style.transform);
}

/** Drags a node by its title area (`dx`, `dy` in screen pixels), slowly like a person. */
async function drag(page: Page, node: Locator, dx: number, dy: number) {
  const box = await node.boundingBox();
  if (!box) throw new Error('node not on screen');
  const x = box.x + 40;
  const y = box.y + 22;
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(x + (dx * i) / 12, y + (dy * i) / 12);
  await page.mouse.up();
}

const close = (a: { x: number; y: number }, b: { x: number; y: number }) => Math.abs(a.x - b.x) < 1.5 && Math.abs(a.y - b.y) < 1.5;

test('a node dragged inside a group keeps its place after a reload; the container grows', async ({ page }) => {
  await open(page);
  const reset = page.getByRole('button', { name: 'Restablecer la disposición del esquema' });
  await expect(reset).toHaveCount(0);

  const web = page.locator('.react-flow__node[data-id="s:srv-web-01"]');
  const group = page.locator('.react-flow__node[data-id="g:grp-produccion"]');
  const before = await flowPosition(web);
  const widthBefore = await flowWidth(group);
  // Up, into the empty space under the header of Producción.
  await drag(page, web, 30, -70);
  await page.waitForTimeout(900);
  const placed = await flowPosition(web);
  expect(placed.y).toBeLessThan(before.y - 30);
  await expect(reset).toBeVisible();
  await page.screenshot({ path: `${OUT}/22x-schematic-layout-custom.png` });

  // Reload: same place, same container (relative to it), button still there.
  await page.reload();
  await settle(page);
  expect(close(await flowPosition(web), placed)).toBe(true);
  await expect(reset).toBeVisible();
  expect(await flowWidth(group)).toBeGreaterThanOrEqual(widthBefore - 1);
});

test('Restablecer glides home, Deshacer brings the personal layout back', async ({ page }) => {
  await open(page);
  const mac = page.locator('.react-flow__node[data-id="mac"]');
  const home = await flowPosition(mac);
  await drag(page, mac, -60, 120);
  await page.waitForTimeout(700);
  const placed = await flowPosition(mac);
  expect(close(placed, home)).toBe(false);

  // The menu: only the framing, or only one group.
  await page.getByRole('button', { name: 'Más opciones de restablecer' }).click();
  await expect(page.getByRole('menuitem', { name: 'Restablecer solo el encuadre' })).toBeVisible();
  await page.screenshot({ path: `${OUT}/22x-schematic-layout-reset-menu.png` });
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: 'Restablecer la disposición del esquema' }).click();
  const toast = page.getByRole('listitem').filter({ hasText: 'Disposición restablecida' });
  await expect(toast).toBeVisible();
  await expect(page.getByRole('button', { name: 'Restablecer la disposición del esquema' })).toHaveCount(0);
  await page.waitForTimeout(1600);
  expect(close(await flowPosition(mac), home)).toBe(true);
  await page.screenshot({ path: `${OUT}/22x-schematic-layout-reset-toast.png` });

  await toast.getByRole('button', { name: 'Deshacer' }).click();
  await page.waitForTimeout(1600);
  expect(close(await flowPosition(mac), placed)).toBe(true);
  await expect(page.getByRole('button', { name: 'Restablecer la disposición del esquema' })).toBeVisible();

  // And it is what is stored: a reload keeps the undone layout.
  await page.reload();
  await settle(page);
  expect(close(await flowPosition(mac), placed)).toBe(true);
});

test('a group moved by its empty area takes its servers along, and only that group resets', async ({ page }) => {
  await open(page);
  const group = page.locator('.react-flow__node[data-id="g:grp-clientes"]');
  const member = page.locator('.react-flow__node[data-id="s:srv-crm-db"]');
  const groupHome = await flowPosition(group);
  const memberHome = await flowPosition(member);
  // Only the padding around the members is empty: grab its bottom-right corner.
  const box = await group.boundingBox();
  if (!box) throw new Error('group not on screen');
  const x = box.x + box.width - 4;
  const y = box.y + box.height - 4;
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(x + (180 * i) / 12, y + (40 * i) / 12);
  await page.mouse.up();
  await page.waitForTimeout(800);
  const groupNow = await flowPosition(group);
  const memberNow = await flowPosition(member);
  expect(groupNow.x - groupHome.x).toBeGreaterThan(60);
  expect(Math.abs(memberNow.x - memberHome.x - (groupNow.x - groupHome.x))).toBeLessThan(1.5);

  await page.getByRole('button', { name: 'Acciones del grupo Clientes' }).click();
  await page.getByRole('menuitem', { name: 'Restablecer la disposición del grupo' }).click();
  await expect(page.getByRole('listitem').filter({ hasText: 'Disposición del grupo restablecida' })).toBeVisible();
  await page.waitForTimeout(1600);
  expect(close(await flowPosition(group), groupHome)).toBe(true);
});

test('the framing (zoom and pan) is kept', async ({ page }) => {
  await open(page);
  const canvas = await page.locator('.react-flow').boundingBox();
  if (!canvas) throw new Error('no canvas');
  await page.mouse.move(canvas.x + canvas.width * 0.4, canvas.y + canvas.height * 0.5);
  for (let i = 0; i < 3; i++) {
    await page.keyboard.down('Control');
    await page.mouse.wheel(0, -100);
    await page.keyboard.up('Control');
    await page.waitForTimeout(60);
  }
  await page.waitForTimeout(900);
  const framed = await viewportTransform(page);
  // The framing alone is not a "personal layout": no Restablecer.
  await expect(page.getByRole('button', { name: 'Restablecer la disposición del esquema' })).toHaveCount(0);
  await page.reload();
  await settle(page);
  expect(await viewportTransform(page)).toBe(framed);
});
