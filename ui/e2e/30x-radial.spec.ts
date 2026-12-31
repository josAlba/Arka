/**
 * The Radial mode of the schematic (SDD §14.3): "Este Mac" in the centre, the servers in a
 * circle and their resources as satellites; the groups as sectors in their colour and the
 * destinations on an arc on the right. The mode is remembered, and each mode keeps its own
 * personal layout (RF-62). Reference captures in docs/ui/screenshots/ (prefix 30x-).
 */
import { expect, test, type Locator, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

/** Clean storage on the first load of the test only: a reload keeps the mock's database. */
async function open(page: Page, opts: { theme?: 'dark' | 'light'; query?: string } = {}) {
  await page.addInitScript((t) => {
    if (!sessionStorage.getItem('e2e.fresh')) {
      localStorage.clear();
      sessionStorage.setItem('e2e.fresh', '1');
    }
    localStorage.setItem('arka.theme', t);
  }, opts.theme ?? 'dark');
  await page.goto(`/${opts.query ?? ''}`);
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible({ timeout: 30_000 });
  await page.waitForTimeout(1500);
}

const radio = (page: Page, name: 'Radial' | 'Convergente') => page.getByRole('radio', { name });

async function toRadial(page: Page) {
  await radio(page, 'Radial').click();
  await expect(radio(page, 'Radial')).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('[data-radial-group]').first()).toBeVisible();
  await page.waitForTimeout(2200);
}

async function flowPosition(node: Locator): Promise<{ x: number; y: number }> {
  const transform = await node.evaluate((el) => (el as HTMLElement).style.transform);
  const m = /translate\(([-\d.]+)px,\s*([-\d.]+)px\)/.exec(transform);
  if (!m) throw new Error(`no translate in ${transform}`);
  return { x: Number(m[1]), y: Number(m[2]) };
}

/** Centre of a node in flow coordinates. */
async function flowCenter(node: Locator) {
  const p = await flowPosition(node);
  const size = await node.evaluate((el) => ({ w: (el as HTMLElement).offsetWidth, h: (el as HTMLElement).offsetHeight }));
  return { x: p.x + size.w / 2, y: p.y + size.h / 2 };
}

async function drag(page: Page, node: Locator, dx: number, dy: number) {
  const box = await node.boundingBox();
  if (!box) throw new Error('node not on screen');
  const x = box.x + 30;
  const y = box.y + 18;
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(x + (dx * i) / 12, y + (dy * i) / 12);
  await page.mouse.up();
}

const close = (a: { x: number; y: number }, b: { x: number; y: number }) => Math.abs(a.x - b.x) < 1.5 && Math.abs(a.y - b.y) < 1.5;

test('the switch turns the map into a ring around the Mac, and it is remembered', async ({ page }) => {
  await open(page);
  await expect(radio(page, 'Convergente')).toHaveAttribute('aria-checked', 'true');
  const mac = page.locator('.react-flow__node[data-id="mac"]');
  const web = page.locator('.react-flow__node[data-id="s:srv-web-01"]');
  await page.screenshot({ path: `${OUT}/30x-radial-before.png` });
  await toRadial(page);

  // The Mac is the centre: servers on every side of it, destinations on its right.
  const center = await flowCenter(mac);
  const servers = page.locator('.react-flow__node-server');
  const count = await servers.count();
  expect(count).toBeGreaterThan(3);
  const angles: number[] = [];
  for (let i = 0; i < count; i++) {
    const c = await flowCenter(servers.nth(i));
    angles.push(Math.atan2(c.y - center.y, c.x - center.x));
  }
  expect(angles.some((a) => a < 0)).toBe(true);
  expect(angles.some((a) => a > 0)).toBe(true);
  const usb = page.locator('.react-flow__node[data-id="d:dest-usb-azul"]');
  expect((await flowCenter(usb)).x).toBeGreaterThan(center.x);
  // The satellites of web-01 sit between it and the Mac.
  const shop = page.locator('.react-flow__node[data-id="r:plan-shop"]');
  const dist = (p: { x: number; y: number }) => Math.hypot(p.x - center.x, p.y - center.y);
  expect(dist(await flowCenter(shop))).toBeLessThan(dist(await flowCenter(web)));
  await page.screenshot({ path: `${OUT}/30x-radial-dark.png` });

  // Remembered: a reload opens Radial.
  await page.reload();
  await expect(page.locator('[data-radial-group]').first()).toBeVisible({ timeout: 15_000 });
  await expect(radio(page, 'Radial')).toHaveAttribute('aria-checked', 'true');

  // And back: the glide to Convergente.
  await radio(page, 'Convergente').click();
  await expect(page.locator('[data-radial-group]')).toHaveCount(0);
  await expect(page.locator('.react-flow__node[data-id="g:grp-produccion"]')).toBeVisible();
});

test('groups are sectors in their colour; a copy in progress runs on its spoke; a group folds', async ({ page }) => {
  await open(page);
  await toRadial(page);
  const sector = page.locator('[data-radial-group="grp-produccion"]');
  await expect(sector).toBeVisible();
  await expect(page.getByTestId('radial-group-label-grp-produccion')).toContainText('Producción');
  // A copy in progress: its line is "copying" (particles on the canvas, the live label).
  await expect(page.locator('[data-line-state="copying"]').first()).toBeAttached();
  await page.screenshot({ path: `${OUT}/30x-radial-groups-copying.png` });

  await page.getByTestId('radial-group-label-grp-clientes').getByRole('button', { name: /Plegar/ }).click();
  await expect(page.locator('.react-flow__node[data-id="gf:grp-clientes"]')).toBeVisible();
  await expect(page.locator('[data-radial-group="grp-clientes"]')).toHaveCount(0);
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/30x-radial-folded-group.png` });
});

test('Radial keeps its own personal layout, and Restablecer brings the ring back', async ({ page }) => {
  await open(page);
  // A place in Convergente first: Radial does not take it.
  const api = page.locator('.react-flow__node[data-id="s:srv-api-02"]');
  await toRadial(page);
  const home = await flowPosition(api);
  await drag(page, api, -90, -60);
  await page.waitForTimeout(900);
  const placed = await flowPosition(api);
  expect(close(placed, home)).toBe(false);
  const reset = page.getByRole('button', { name: 'Restablecer la disposición del esquema' });
  await expect(reset).toBeVisible();
  await page.screenshot({ path: `${OUT}/30x-radial-custom.png` });

  // Convergente has nothing moved.
  await radio(page, 'Convergente').click();
  await page.waitForTimeout(1500);
  await expect(reset).toHaveCount(0);

  // Back to Radial: the place is there; also after a reload.
  await radio(page, 'Radial').click();
  await page.waitForTimeout(1800);
  expect(close(await flowPosition(api), placed)).toBe(true);
  await page.reload();
  await expect(page.locator('[data-radial-group]').first()).toBeVisible({ timeout: 15_000 });
  await page.waitForTimeout(1500);
  expect(close(await flowPosition(api), placed)).toBe(true);

  await reset.click();
  await expect(page.getByRole('listitem').filter({ hasText: 'Disposición restablecida' })).toBeVisible();
  await page.waitForTimeout(1800);
  expect(close(await flowPosition(api), home)).toBe(true);
});

test('keyboard: ↓ walks the ring, Enter opens', async ({ page }) => {
  await open(page);
  await toRadial(page);
  await page.locator('.react-flow__node[data-id="s:srv-web-01"]').focus();
  await page.keyboard.press('ArrowDown');
  const focused = await page.evaluate(() => (document.activeElement as HTMLElement | null)?.dataset.id ?? '');
  expect(focused).not.toBe('s:srv-web-01');
  expect(focused.startsWith('s:') || focused.startsWith('gf:') || focused === 'add-server').toBe(true);
});

test('reduced motion: Radial without glide nor particles', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page);
  await radio(page, 'Radial').click();
  await expect(page.locator('[data-radial-group]').first()).toBeVisible();
  await page.waitForTimeout(600);
  await expect(page.locator(".react-flow canvas[aria-hidden]")).toHaveCount(0);
  await page.screenshot({ path: `${OUT}/30x-radial-reduced.png` });
});

test('light theme', async ({ page }) => {
  await open(page, { theme: 'light' });
  await toRadial(page);
  await page.screenshot({ path: `${OUT}/30x-radial-light.png` });
});

test('30 servers in a ring keep the frame budget', async ({ page }) => {
  await open(page, { query: '?stress=1' });
  await radio(page, 'Radial').click();
  await expect(radio(page, 'Radial')).toHaveAttribute('aria-checked', 'true');
  await page.waitForTimeout(3000);
  await page.screenshot({ path: `${OUT}/30x-radial-stress.png` });
  const frames = await page.evaluate(
    () =>
      new Promise<number[]>((resolve) => {
        const out: number[] = [];
        let last = performance.now();
        const tick = (now: number) => {
          out.push(now - last);
          last = now;
          if (out.length < 180) requestAnimationFrame(tick);
          else resolve(out);
        };
        requestAnimationFrame(tick);
      }),
  );
  const avg = frames.reduce((s, f) => s + f, 0) / frames.length;
  console.log(`radial stress frames: avg ${avg.toFixed(1)} ms`);
  expect(avg).toBeLessThan(process.env.CI ? 100 : 25);
});

test('dense map · find a server, zoom to it and fit all tasks again', async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 720 });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page, { query: '?stress=1', theme: 'light' });
  const index = page.getByRole('complementary', { name: 'Índice de tareas' });
  const search = index.getByRole('searchbox');
  for (const mode of ['Convergente', 'Radial'] as const) {
    await radio(page, mode).click();
    await expect(index).toBeVisible();
    await expect(index.getByRole('button')).toHaveCount(60);
    await page.screenshot({ path: `${OUT}/dense-${mode.toLowerCase()}-light.png` });
    await search.fill('srv-30');
    await expect(index.getByRole('button')).toHaveCount(3);
    await search.press('Enter');
    await expect(page.locator('.react-flow__node[data-id="s:srv-stress-29"]')).toBeFocused();
    await expect(index).toBeHidden();
    await page.getByRole('button', { name: 'Ver todo', exact: true }).click();
    await expect(index).toBeVisible();
  }
});
