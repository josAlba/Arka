/**
 * Git on the servers (SDD §6.14, §14.10) against the mock backend: the "Repositorios"
 * section of the server panel (capability, detection, adding a path), the Git view (status,
 * graph with lanes, pills and the HEAD halo, the commit detail), fetch and pull with the
 * commits that arrive, a destructive reset that needs the branch typed and takes a safety
 * copy, a checkout from a pill, the read-only mode, "Ver ficheros", ⌘K and the reduced
 * motion variant, plus the reference captures in docs/ui/screenshots/ (prefix 11x-).
 */
import { expect, test, type Locator, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(90_000);

async function openSchematic(page: Page, theme: 'dark' | 'light' = 'dark', reduced = false) {
  await page.setViewportSize({ width: 1440, height: 900 });
  if (reduced) await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto('/');
  await expect(page.locator('.react-flow__node[data-id="s:srv-web-01"]')).toBeVisible();
  await page.waitForTimeout(600);
}

async function openPanel(page: Page, serverId: string, name: string) {
  await page.locator(`.react-flow__node[data-id="s:${serverId}"]`).click({ position: { x: 40, y: 20 } });
  const panel = page.getByRole('complementary', { name });
  await expect(panel.getByTestId('panel-repositories')).toBeVisible();
  return panel;
}

async function openShop(page: Page, theme: 'dark' | 'light' = 'dark', reduced = false): Promise<Locator> {
  await openSchematic(page, theme, reduced);
  const panel = await openPanel(page, 'srv-web-01', 'web-01');
  await panel.getByRole('button', { name: 'Ver el repositorio shop' }).click();
  const win = page.getByTestId('git-window');
  await expect(win.getByTestId('git-branch')).toHaveText('main');
  await expect(win.locator('[data-commit]').first()).toBeVisible();
  return win;
}

test('server panel · repositories, capability, detection and a typed path', async ({ page }) => {
  await openSchematic(page);
  const panel = await openPanel(page, 'srv-web-01', 'web-01');
  const section = panel.getByTestId('panel-repositories');
  await expect(section.getByTestId('git-capability')).toContainText('git 2.43.0 · comandos');
  await expect(section.getByRole('button', { name: 'Ver el repositorio shop' })).toBeVisible();
  await expect(section.getByRole('button', { name: 'Ver el repositorio blog' })).toHaveCount(0);
  await section.scrollIntoViewIfNeeded();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/11x-server-panel-repositories.png` });
  // The first detection finds the blog.
  await section.getByRole('button', { name: 'Detectar' }).click();
  await expect(page.getByText('1 repositorio nuevo')).toBeVisible();
  await expect(section.getByRole('button', { name: 'Ver el repositorio blog' })).toBeVisible();
  await section.getByRole('button', { name: 'Detectar' }).click();
  await expect(page.getByText('No hay repositorios nuevos')).toBeVisible();
  // A path inside a working tree opens it; a path without one says so.
  await section.getByRole('button', { name: 'Añadir ruta…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Añadir un repositorio' });
  await dialog.getByRole('textbox').fill('/tmp/nada');
  await dialog.getByRole('button', { name: 'Añadir' }).click();
  await expect(dialog.getByText('No hay ningún repositorio Git en esa ruta.')).toBeVisible();
  await dialog.getByRole('textbox').fill('/var/www/shop/src');
  await dialog.getByRole('button', { name: 'Añadir' }).click();
  await expect(page.getByTestId('git-window')).toBeVisible();
  await expect(page.getByTestId('git-window').getByRole('heading', { name: /Git · shop/ })).toBeVisible();
  // The activity keeps the audit.
  await page.keyboard.press('Escape');
  await page.goto('/#/catalog');
  await page.getByRole('tab', { name: 'Actividad' }).click();
  await expect(page.getByText('Repositorio Git detectado en web-01: /var/www/blog (con comandos)')).toBeVisible();
});

test('git view · status, graph with lanes and pills, the detail of a commit', async ({ page }) => {
  const win = await openShop(page);
  const status = win.getByTestId('git-status');
  await expect(status.getByTestId('git-ahead-behind')).toContainText('origin/main');
  await expect(status.getByTestId('git-changes')).toContainText('3 cambios');
  // Pills: the current branch, its remote and the tags.
  await expect(win.locator('[data-ref="main"][data-kind="local"]')).toBeVisible();
  await expect(win.locator('[data-ref="origin/main"]')).toBeVisible();
  await expect(win.locator('[data-ref="v1.2.0"][data-kind="tag"]')).toBeVisible();
  await expect(win.getByTestId('git-head-halo')).toBeVisible();
  // Merges draw a second lane.
  expect(await win.locator('[data-commit] svg circle[r="5"]').count()).toBeGreaterThan(0);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/11x-git-graph.png` });
  await status.getByTestId('git-changes').click();
  await expect(win.getByText('storage/debug.log')).toBeVisible();
  await page.screenshot({ path: `${OUT}/11x-git-changes.png` });
  await status.getByTestId('git-changes').click();
  // A commit: its message, author and files.
  await win.locator('[data-commit]').filter({ hasText: 'Corrige el redondeo del IVA' }).click();
  const detail = win.getByTestId('git-commit-panel');
  await expect(detail.getByText('Luis Romero')).toBeVisible();
  await expect(detail.getByText('src/Cart.php')).toBeVisible();
  await page.screenshot({ path: `${OUT}/11x-git-commit.png` });
  // Keyboard: arrows move the selection.
  await win.locator('[data-commit][aria-selected="true"]').focus();
  await page.keyboard.press('ArrowUp');
  await expect(win.locator('[data-commit][aria-selected="true"]')).not.toContainText('Corrige el redondeo');
  // The oldest commits load as the list scrolls (pages of 200, virtualised).
  await win.getByTestId('git-graph').evaluate((el) => el.scrollTo(0, el.scrollHeight));
  await expect(win.locator('[data-commit]').filter({ hasText: 'Primera versión de la tienda' })).toBeVisible();
});

test('git view · fetch and pull bring the remote commits', async ({ page }) => {
  const win = await openShop(page);
  const behind = win.getByTestId('git-ahead-behind');
  await win.getByRole('button', { name: 'Fetch', exact: true }).click();
  const dialog = page.getByTestId('git-operation-dialog');
  await expect(dialog.getByText('No se perderá nada.')).toBeVisible();
  await page.getByTestId('git-run').click();
  await expect(page.getByText(/Fetch terminado/)).toBeVisible();
  await expect(behind).toContainText('2');
  await expect(win.locator('[data-commit]').filter({ hasText: 'Sube el límite de subida de imágenes' })).toBeVisible();
  // Pull, fast-forward only by default.
  await win.getByRole('button', { name: 'Pull', exact: true }).first().click();
  await expect(page.getByTestId('git-operation-dialog').getByText('Traerá 2 commits.')).toBeVisible();
  await page.screenshot({ path: `${OUT}/11x-git-pull.png` });
  await page.getByTestId('git-run').click();
  await expect(page.getByText(/Pull terminado/)).toBeVisible();
  const head = win.locator('[data-commit][data-head]');
  await expect(head).toContainText('Sube el límite de subida de imágenes');
});

test('git view · a destructive reset needs the branch typed and takes a safety copy', async ({ page }) => {
  const win = await openShop(page);
  await win.locator('[data-commit]').filter({ hasText: "Merge branch 'develop' (versión 1.2)" }).click();
  await win.getByTestId('git-commit-panel').getByRole('button', { name: 'reset --hard a este commit…' }).click();
  const dialog = page.getByTestId('git-operation-dialog');
  await expect(dialog).toHaveAttribute('data-destructive', 'true');
  await expect(dialog.getByText('Esta operación descarta trabajo en el servidor.')).toBeVisible();
  await expect(dialog.getByText('2 ficheros modificados se perderán')).toBeVisible();
  await expect(dialog.getByText(/commits dejarán de estar en la rama/)).toBeVisible();
  await expect(dialog.getByText('Copia de la tarea «/var/www (SFTP)» antes de tocar nada')).toBeVisible();
  const run = page.getByTestId('git-run');
  await expect(run).toBeDisabled();
  await dialog.getByRole('textbox', { name: 'Nombre de la rama' }).fill('mian');
  await expect(run).toBeDisabled();
  await dialog.getByRole('textbox', { name: 'Nombre de la rama' }).fill('main');
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/11x-git-destructive.png` });
  await run.click();
  await expect(page.getByText(/reset --hard a .* terminado.*Copia previa hecha y protegida/)).toBeVisible();
  await expect(win.locator('[data-commit][data-head]')).toContainText("Merge branch 'develop' (versión 1.2)");
  // Checkout from a pill (double click): with the untracked file left, it asks first.
  await win.locator('[data-ref="develop"]').dblclick();
  const checkout = page.getByTestId('git-operation-dialog');
  await expect(checkout.getByText('Escribe develop para confirmar')).toBeVisible();
  await checkout.getByRole('textbox', { name: 'Nombre de la rama' }).fill('develop');
  await page.getByTestId('git-run').click();
  await expect(win.getByTestId('git-branch')).toHaveText('develop');
});

test('git view · read-only repository (SSH without exec): no operations', async ({ page }) => {
  await openSchematic(page);
  const panel = await openPanel(page, 'srv-legacy', 'legacy');
  await expect(panel.getByTestId('git-capability')).toContainText('El acceso no ejecuta comandos · solo lectura');
  await panel.getByRole('button', { name: 'Ver el repositorio legacy-app' }).click();
  const win = page.getByTestId('git-window');
  await expect(win.getByTestId('git-readonly-badge')).toContainText('Solo lectura · SFTP');
  await expect(win.getByText('Solo lectura: no hay operaciones')).toBeVisible();
  await expect(win.getByRole('button', { name: 'Fetch', exact: true })).toHaveCount(0);
  await expect(win.getByTestId('git-changes')).toContainText('Cambios probables');
  await win.locator('[data-commit]').first().click();
  await expect(win.getByTestId('git-commit-panel').getByText('En solo lectura no se comparan los ficheros de los commits.')).toBeVisible();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/11x-git-readonly.png` });
});

test('git view · files, terminal, ⌘K, light theme and reduced motion', async ({ page }) => {
  const win = await openShop(page, 'light');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/11x-git-graph-light.png` });
  await win.getByRole('button', { name: 'Ver ficheros' }).click();
  const files = page.getByTestId('files-window');
  await expect(files).toBeVisible();
  // The Git window leaves (its exit animation runs while the explorer opens): only then is
  // the explorer the one dialog the next keys go to.
  await expect(win).toHaveCount(0);
  // The explorer opened at the repository, which is also one of its places.
  await expect(files.getByRole('navigation', { name: 'Lugares' }).getByRole('button', { name: /shop/ }).last()).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(files).toHaveCount(0);
  // ⌘K → "Abrir repositorio". A modal dialog hides the rest of the page from the
  // accessibility tree while it is open: wait for the palette to leave before looking for
  // the buttons of the Git window, and for the window to show its repository.
  await page.keyboard.press('ControlOrMeta+k');
  const palette = page.getByRole('dialog', { name: 'Paleta de comandos' });
  await expect(palette).toBeVisible();
  await page.keyboard.type('repositorio shop');
  await palette.getByRole('option', { name: /Abrir repositorio shop · web-01/ }).click();
  await expect(palette).toHaveCount(0);
  const reopened = page.getByTestId('git-window');
  await expect(reopened.getByTestId('git-branch')).toHaveText('main');
  await expect(reopened.getByRole('button', { name: /Abrir terminal/ })).toBeVisible();
});

test('git view · reduced motion keeps every state readable', async ({ page }) => {
  const win = await openShop(page, 'dark', true);
  await expect(win.getByTestId('git-head-halo')).toBeVisible();
  await win.getByRole('button', { name: 'Fetch', exact: true }).click();
  await page.getByTestId('git-run').click();
  await expect(win.locator('[data-commit]').filter({ hasText: 'Sube el límite' })).toBeVisible();
  await page.screenshot({ path: `${OUT}/11x-git-reduced.png` });
});
