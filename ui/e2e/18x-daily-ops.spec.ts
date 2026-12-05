/**
 * The daily operations (SDD §10.12–§10.14) against the mock backend: the scripts of a task with "Probar", the run conditions in
 * Ajustes and "Copiar ahora" on battery (`?battery=1`), the calendar of copies (week, day and
 * dragging a block), the report in Registro, the e-mail settings and the import of
 * `~/.ssh/config`. Reference captures in docs/ui/screenshots/ (prefix 18x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES', timezoneId: 'Europe/Madrid' });
test.setTimeout(120_000);

async function open(page: Page, path: string) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(path);
}

test('scripts · editor with Probar and the shell and secret warnings', async ({ page }) => {
  await open(page, '/#/tasks');
  await page.getByRole('button', { name: 'Nueva tarea' }).first().waitFor();
  // Edit the files task of web-01 (it has SFTP: scripts can run), then go to the options step.
  await page.getByPlaceholder('Buscar tarea o servidor').fill('www');
  await expect(page.getByRole('row')).toHaveCount(2);
  await page.getByRole('row').nth(1).getByRole('button', { name: /^Editar|Más acciones/ }).first().click();
  const edit = page.getByRole('menuitem', { name: /Editar/ });
  if (await edit.count()) await edit.first().click();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('button', { name: /Opciones/ }).first().click();
  const hooks = dialog.getByRole('region', { name: 'Scripts antes y después' });
  await hooks.scrollIntoViewIfNeeded();
  await hooks.getByRole('button', { name: /Añadir script · Antes de la copia/ }).click();
  const before = page.getByTestId('hook-before');
  await before.getByLabel('Programa · Antes de la copia').fill('sh');
  await expect(before.getByRole('note')).toContainText('Estás usando un shell');
  await before.getByLabel('Programa · Antes de la copia').fill('/usr/local/bin/mantenimiento');
  await before.getByRole('button', { name: 'Añadir argumento' }).click();
  await before.getByLabel('Argumentos 1 · Antes de la copia').fill('on');
  await before.getByRole('button', { name: 'Añadir argumento' }).click();
  await before.getByLabel('Argumentos 2 · Antes de la copia').fill('{plan}');
  await before.getByRole('button', { name: 'Probar' }).click();
  await expect(page.getByTestId('hook-test-result')).toContainText('Salió con el código 0');
  await page.waitForTimeout(300);
  await hooks.screenshot({ path: `${OUT}/18x-hooks-editor.png` });
  // A secret in an argument is refused by the backend.
  await before.getByLabel('Argumentos 2 · Antes de la copia').fill('--password=S3cret');
  await expect(before.getByRole('note')).toContainText('No escribas contraseñas');
  await before.getByRole('button', { name: 'Probar' }).click();
  await expect(before.getByText('parece una contraseña')).toBeVisible();
});

test('conditions · Ajustes and "Copiar ahora" on battery asks first', async ({ page }) => {
  await open(page, '/?battery=1#/settings');
  const section = page.locator('#settings-conditions');
  await section.scrollIntoViewIfNeeded();
  await expect(section.getByTestId('power-now')).toContainText('Con batería');
  await expect(section.getByTestId('wake-state')).toContainText('administrador');
  await section.getByRole('button', { name: 'Añadir red' }).waitFor();
  await section.getByLabel(/Nombre de la red/).fill('Oficina');
  await section.getByRole('button', { name: 'Añadir red' }).click();
  await expect(section.getByText('Oficina')).toBeVisible();
  await page.waitForTimeout(300);
  await section.screenshot({ path: `${OUT}/18x-conditions.png` });

  await page.goto('/?battery=1#/tasks');
  await expect(page.getByTestId('deferred-badge').first()).toContainText('Esperando corriente');
  await page.getByRole('button', { name: /^Copiar ahora/ }).first().click();
  const confirm = page.getByRole('alertdialog').or(page.getByRole('dialog'));
  await expect(confirm).toContainText('No se cumplen las condiciones');
  await confirm.getByRole('button', { name: 'Copiar igualmente' }).click();
  await expect(confirm).toHaveCount(0);
});

test('calendar · week, day and dragging a block', async ({ page }) => {
  await open(page, '/#/tasks');
  await page.getByRole('radio', { name: 'Calendario' }).click();
  const calendar = page.getByTestId('calendar');
  await expect(calendar.getByTestId('calendar-block').first()).toBeVisible();
  await expect(calendar.getByTestId('band-verification').first()).toBeAttached();
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/18x-calendar.png` });

  await calendar.getByRole('radio', { name: 'Día' }).click();
  await expect(calendar.getByTestId('calendar-range')).not.toContainText('–');
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/18x-calendar-day.png` });

  // Drag a future block one hour later (tomorrow: late at night today has none left).
  await calendar.getByRole('button', { name: 'Siguiente' }).click();
  // The previous day stays on screen until the next one arrives: wait for it.
  await expect(calendar).not.toHaveAttribute('aria-busy', 'true');
  const block = calendar.locator('[data-testid="calendar-block"][data-kind="scheduled"]').first();
  await block.scrollIntoViewIfNeeded();
  const box = await block.boundingBox();
  if (!box) throw new Error('no block');
  await page.mouse.move(box.x + 6, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 30, box.y + box.height / 2, { steps: 4 });
  await page.mouse.move(box.x + 58, box.y + box.height / 2, { steps: 4 });
  await page.mouse.up();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toContainText(/Cambiar la hora de/);
  const preview = dialog.getByTestId('retime-preview');
  if (await preview.count()) {
    await expect(preview.getByRole('listitem')).toHaveCount(5);
    await dialog.getByRole('button', { name: 'Guardar' }).click();
    await expect(page.getByText('Programación cambiada')).toBeVisible();
  } else {
    await expect(dialog).toContainText('programación compleja');
    await dialog.getByRole('button', { name: 'Cancelar' }).click();
  }
});

for (const theme of ['dark', 'light'] as const) {
  test(`calendar · short copies keep their icon whole and never cover each other (${theme})`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.addInitScript((t) => {
      localStorage.clear();
      localStorage.setItem('arka.theme', t);
    }, theme);
    await page.goto('/#/tasks');
    await page.getByRole('radio', { name: 'Calendario' }).click();
    const calendar = page.getByTestId('calendar');
    for (const view of ['Semana', 'Día'] as const) {
      await calendar.getByRole('radio', { name: view }).click();
      await expect(calendar).not.toHaveAttribute('aria-busy', 'true');
      await expect(calendar.getByTestId('calendar-block').first()).toBeVisible();
      await page.waitForTimeout(900);
      // Measured in the page: every block is wide enough for its icon, the icon is inside it,
      // and no two blocks of the calendar overlap.
      const problems = await calendar.evaluate((root) => {
        const out: string[] = [];
        const blocks = [...root.querySelectorAll<HTMLElement>('[data-testid="calendar-block"]')];
        const boxes = blocks.map((b) => ({ b, r: b.getBoundingClientRect() }));
        for (const { b, r } of boxes) {
          const icon = b.querySelector('svg')?.getBoundingClientRect();
          if (r.width < 19.5) out.push(`narrow ${b.getAttribute('aria-label')}: ${r.width}`);
          if (!icon || icon.left < r.left - 0.5 || icon.right > r.right + 0.5) out.push(`icon clipped ${b.getAttribute('aria-label')}`);
          if (!b.querySelector('[data-testid="calendar-block-name"]') && !b.getAttribute('aria-label')?.length) out.push('no name');
        }
        for (let i = 0; i < boxes.length; i++)
          for (let j = i + 1; j < boxes.length; j++) {
            const a = boxes[i]?.r;
            const c = boxes[j]?.r;
            if (a && c && a.left < c.right - 0.5 && c.left < a.right - 0.5 && a.top < c.bottom - 0.5 && c.top < a.bottom - 0.5) out.push(`overlap ${i} ${j}`);
          }
        return out;
      });
      expect(problems).toEqual([]);
      await page.screenshot({ path: `${OUT}/18x-calendar-${view === 'Día' ? 'day' : 'week'}-${theme}.png` });
    }
  });
}

test('report · Registro → Informe and export', async ({ page }) => {
  await open(page, '/#/catalog');
  await page.getByRole('tab', { name: 'Informe' }).click();
  const report = page.getByTestId('report-view');
  await expect(report).toContainText('Informe de Arka');
  await expect(report).toContainText('Copias correctas');
  await expect(report).toContainText('Verificación');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/18x-report.png` });
  await report.getByRole('button', { name: 'Exportar a HTML' }).click();
  await expect(page.getByText(/Informe guardado en/)).toBeVisible();
});

test('email · server, password, test send and alerts', async ({ page }) => {
  await open(page, '/#/settings');
  const section = page.locator('#settings-email');
  await section.scrollIntoViewIfNeeded();
  await section.getByLabel('Servidor SMTP').fill('smtp.ejemplo.com');
  await section.getByLabel('Remitente').fill('arka@ejemplo.com');
  await section.getByLabel('Destinatarios').fill('ana@ejemplo.com, ops@ejemplo.com');
  await section.getByRole('radio', { name: 'Sin cifrar' }).click();
  await expect(section.getByRole('alert')).toContainText('en claro');
  await section.getByRole('radio', { name: 'STARTTLS' }).click();
  await section.getByRole('button', { name: 'Guardar el email' }).click();
  await section.getByLabel('Contraseña', { exact: true }).fill('app-password');
  await section.getByRole('button', { name: 'Guardar contraseña' }).click();
  await expect(section.getByText('Guardada en el llavero')).toBeVisible();
  await section.getByRole('button', { name: 'Enviar email de prueba' }).click();
  await expect(page.getByText(/Email de prueba enviado a ana@ejemplo.com, ops@ejemplo.com/)).toBeVisible();
  await page.waitForTimeout(300);
  await section.screenshot({ path: `${OUT}/18x-email-settings.png` });
});

test('ssh · import from ~/.ssh/config', async ({ page }) => {
  await open(page, '/#/servers');
  await page.getByRole('button', { name: 'Importar desde ~/.ssh/config' }).click();
  const dialog = page.getByRole('dialog');
  const table = dialog.getByTestId('ssh-import');
  await expect(table).toContainText('tienda-prod');
  await expect(table).toContainText('vía bastión bastion.example.com');
  await expect(table).toContainText('Agente SSH disponible');
  await expect(dialog).toContainText('No se importan: *, *.example.com');
  await page.waitForTimeout(300);
  await dialog.screenshot({ path: `${OUT}/18x-ssh-import.png` });
  await dialog.getByRole('button', { name: /^Importar \d+ servidores?$/ }).click();
  await expect(page.getByText(/servidores? importados?/)).toBeVisible();
  await expect(page.getByText('tienda-prod').first()).toBeVisible();
});
