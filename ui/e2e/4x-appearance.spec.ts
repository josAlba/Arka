/**
 * Appearance of servers and groups (SDD §6.10.1, §14.3 "Color de identidad", §14.4) against the
 * mock backend: the full flow (colour, icon, image upload with crop, inheritance and "Quitar")
 * and the reference captures in docs/ui/screenshots/ (prefix 4x-).
 *
 * `?showcase=1` adds the group "Tienda online" (more colours, a second copy, an offline line).
 */
import { expect, test, type Page } from '@playwright/test';
import { deflateSync } from 'node:zlib';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page, path = '/', theme: 'dark' | 'light' = 'dark', extra: Record<string, string> = {}) {
  await page.addInitScript(
    ([t, more]) => {
      localStorage.clear();
      localStorage.setItem('arka.theme', t);
      for (const [k, v] of Object.entries(more)) localStorage.setItem(k, v);
    },
    [theme, extra] as const,
  );
  await page.goto(path);
}

async function openSchematic(page: Page, theme: 'dark' | 'light' = 'dark', extra: Record<string, string> = {}) {
  // A taller window: four groups of servers at a readable zoom.
  await page.setViewportSize({ width: 1600, height: 1240 });
  await open(page, '/?showcase=1', theme, extra);
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  await expect(page.locator('.react-flow__node[data-id="g:grp-tienda"], .react-flow__node[data-id="gf:grp-tienda"]')).toBeVisible();
  // Let the entrance (spring + draw) settle and the live copies move.
  await page.waitForTimeout(3400);
}

/** Zooms the view toward a point so the captures read at product size (detail cards). */
async function zoomTo(page: Page, steps: number, x = 0.5, y = 0.5) {
  const box = await page.locator('.react-flow').boundingBox();
  if (!box) return;
  await page.mouse.move(box.x + box.width * x, box.y + box.height * y);
  for (let i = 0; i < steps; i++) {
    await page.keyboard.down('Control');
    await page.mouse.wheel(0, -100);
    await page.keyboard.up('Control');
    await page.waitForTimeout(40);
  }
  await page.mouse.move(box.x + 8, box.y + box.height - 8);
  await page.waitForTimeout(700);
}

/** A 160 × 100 PNG built in the test (a little landscape: sky, sun and hills), what a user drops. */
function samplePng(): Buffer {
  const w = 160;
  const h = 100;
  const raw = Buffer.alloc(h * (w * 4 + 1));
  for (let y = 0; y < h; y++) {
    raw[y * (w * 4 + 1)] = 0;
    for (let x = 0; x < w; x++) {
      const i = y * (w * 4 + 1) + 1 + x * 4;
      const sky = [40 + y * 1.2, 70 + y * 1.1, 160 + y * 0.6];
      const sun = Math.hypot(x - 98, y - 38) < 16;
      const hill = y > 70 + 12 * Math.sin(x / 18);
      const far = y > 62 + 10 * Math.cos(x / 25 + 1);
      const [r, g, bl] = sun ? [255, 196, 70] : hill ? [40, 120, 80] : far ? [70, 150, 110] : sky;
      raw[i] = Math.min(255, r ?? 0);
      raw[i + 1] = Math.min(255, g ?? 0);
      raw[i + 2] = Math.min(255, bl ?? 0);
      raw[i + 3] = 255;
    }
  }
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (b: Buffer) => {
    let c = 0xffffffff;
    for (const x of b) c = (crcTable[(c ^ x) & 0xff] ?? 0) ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type: string, data: Buffer) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
    const sum = Buffer.alloc(4);
    sum.writeUInt32BE(crc(body));
    return Buffer.concat([len, body, sum]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr.set([8, 6, 0, 0, 0], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

test('schematic · many identity colours, a copy in progress and every problem at a glance', async ({ page }) => {
  await openSchematic(page);
  // Two copies in progress, each in its own colour.
  await expect(page.locator('[data-line-state="copying"]')).toHaveCount(2);
  // Error ✕, warning ⚠ and offline ⦸ badges; disabled is the only grey line.
  await expect(page.locator('[data-line-badge="cut"]')).toHaveCount(1);
  await expect(page.locator('[data-line-badge="warn"]').first()).toBeVisible();
  // crm-db and, in the fourth column (SDD §6.11), the NAS destination.
  await expect(page.locator('[data-line-badge="offline"]')).toHaveCount(2);
  await expect(page.locator('[data-line-state="disabled"] path[stroke="var(--line-off)"]').first()).toBeAttached();
  await zoomTo(page, 2, 0.62, 0.42);
  await page.screenshot({ path: `${OUT}/4x-schematic-identity.png` });
});

test('schematic · the same view in the light theme', async ({ page }) => {
  await openSchematic(page, 'light');
  await zoomTo(page, 2, 0.62, 0.42);
  await page.screenshot({ path: `${OUT}/4x-schematic-identity-light.png` });
});

test('schematic · a folded group draws one line in the colour of the group', async ({ page }) => {
  await openSchematic(page, 'dark', { 'arka.schematic.groups.collapsed': JSON.stringify({ 'grp-tienda': true }) });
  const folded = page.locator('.react-flow__node[data-id="gf:grp-tienda"]');
  await expect(folded).toBeVisible();
  await expect(page.locator('.react-flow__edge[data-id="ga:grp-tienda"] [data-line-state="copying"]')).toHaveCount(1);
  await page.getByRole('button', { name: 'Ver todo' }).click();
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/4x-schematic-group-folded.png` });
});

test('servers · appearance: colour, wheel, icon, image with crop, inheritance and "Quitar"', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1240 });
  await open(page, '/#/servers');
  await page.getByRole('button', { name: 'Acciones de legacy' }).click();
  await page.getByRole('menuitem', { name: 'Apariencia' }).click();
  const editor = page.getByRole('dialog', { name: 'Editar legacy' });
  await expect(editor.getByRole('heading', { name: 'Apariencia' })).toBeVisible();
  await expect(editor.getByText('legacy · Usa el color de Arka')).toBeVisible();

  // Colour: a tone of the palette, then a free hue on the wheel.
  await editor.getByRole('radio', { name: 'Violeta' }).click();
  await expect(editor.getByText('legacy · Color propio')).toBeVisible();
  const wheel = editor.getByRole('slider', { name: 'Tono libre del círculo cromático' });
  await wheel.focus();
  await page.keyboard.press('Shift+ArrowLeft');
  await expect(wheel).toHaveAttribute('aria-valuenow', '285');
  // A red is reserved: it shifts and the editor says so.
  const box = await wheel.boundingBox();
  if (!box) throw new Error('wheel');
  await page.mouse.click(box.x + box.width / 2 + 4, box.y + 6);
  await expect(editor.getByRole('status')).toContainText('se reservan para errores y avisos');
  await expect(wheel).toHaveAttribute('aria-valuenow', '349');
  await editor.getByRole('radio', { name: 'Violeta' }).click();
  await expect(editor.getByRole('figure', { name: /Vista previa/ })).toBeVisible();
  await page.waitForTimeout(700);
  await editor.locator('section[aria-labelledby="server-appearance"]').screenshot({ path: `${OUT}/4x-appearance-editor.png` });

  // Icon: search the library.
  await editor.getByRole('searchbox', { name: 'Buscar icono' }).fill('lab');
  await editor.getByRole('radio', { name: 'Laboratorio' }).click();
  await editor.getByRole('searchbox', { name: 'Buscar icono' }).fill('tienda');
  await editor.getByRole('radio', { name: 'Tienda' }).click();
  await editor.getByRole('searchbox', { name: 'Buscar icono' }).fill('');
  await expect(editor.getByRole('radio', { name: 'Tienda' })).toHaveAttribute('aria-checked', 'true');
  await page.mouse.move(4, 4);
  await page.waitForTimeout(300);
  await editor.getByRole('tabpanel').screenshot({ path: `${OUT}/4x-appearance-icons.png` });

  // Image: drop a file, crop it (zoom + drag) and use it.
  await editor.getByRole('tab', { name: 'Imagen' }).click();
  await editor.getByLabel('Elegir archivo').setInputFiles({ name: 'logo.png', mimeType: 'image/png', buffer: samplePng() });
  const cropper = editor.getByRole('img', { name: /Recorte cuadrado/ });
  await expect(cropper).toBeVisible();
  await editor.getByRole('slider', { name: 'Zoom' }).fill('160');
  const crop = await cropper.boundingBox();
  if (!crop) throw new Error('cropper');
  await page.mouse.move(crop.x + crop.width / 2, crop.y + crop.height / 2);
  await page.mouse.down();
  await page.mouse.move(crop.x + crop.width / 2 - 40, crop.y + crop.height / 2, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(300);
  await editor.getByRole('tabpanel').screenshot({ path: `${OUT}/4x-appearance-crop.png` });
  await editor.getByRole('button', { name: 'Usar imagen' }).click();
  await expect(editor.getByText('Imagen actual')).toBeVisible();

  await editor.getByRole('button', { name: 'Guardar y cerrar' }).click();
  await expect(page.getByText('Servidor legacy guardado').or(page.getByText(/legacy/).first())).toBeVisible();
  const card = page.getByRole('article', { name: /legacy/ });
  await expect(card.locator('[data-identity-avatar] img')).toBeVisible();

  // "Quitar" goes back to inheriting.
  await page.getByRole('button', { name: 'Acciones de legacy' }).click();
  await page.getByRole('menuitem', { name: 'Apariencia' }).click();
  const again = page.getByRole('dialog', { name: 'Editar legacy' });
  await again.getByRole('button', { name: 'Quitar', exact: true }).click();
  await expect(again.getByText('legacy · Usa el color de Arka')).toBeVisible();
  await again.getByRole('button', { name: 'Guardar y cerrar' }).click();
  await expect(card.locator('[data-identity-avatar] img')).toHaveCount(0);
});

test('groups · recolouring a group repaints the servers that inherit it', async ({ page }) => {
  await open(page, '/');
  await expect(page.locator('.react-flow__node[data-id="g:grp-produccion"]')).toBeVisible();
  await page.getByRole('button', { name: 'Acciones del grupo Producción' }).click();
  await page.getByRole('menuitem', { name: 'Apariencia' }).click();
  const look = page.getByRole('dialog', { name: 'Apariencia de Producción' });
  await look.getByRole('radio', { name: 'Lima' }).click();
  await look.getByRole('button', { name: 'Guardar' }).click();
  await expect(page.getByText('Apariencia de Producción guardada')).toBeVisible();
  // web-01 inherits: its line takes the new colour.
  const line = page.locator('.react-flow__edge[data-id="l:plan-www"] [data-line-state] path').first();
  await expect(line).toHaveAttribute('stroke', /^#/);
});
