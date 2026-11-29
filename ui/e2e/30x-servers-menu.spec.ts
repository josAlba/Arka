/**
 * «Servidores ▾» in the top bar (SDD §14.2): the server views (the list, Git, Bases de datos and
 * Contenedores) in a Radix submenu, opened with the mouse or the keyboard; the entry wears the
 * sliding mark for any of them; «Explorador de ficheros…» and «Terminal…» ask for the server or
 * open the only one that can. Reference captures 30x-.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page, path: string, opts: { theme?: 'dark' | 'light'; reduced?: boolean } = {}) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(
    ({ theme, reduced }) => {
      localStorage.clear();
      localStorage.setItem('arka.theme', theme);
      if (reduced) localStorage.setItem('arka.motion', 'reduced');
    },
    { theme: opts.theme ?? 'dark', reduced: opts.reduced ?? false },
  );
  await page.goto(path);
}

const nav = (page: Page) => page.getByRole('navigation', { name: 'Secciones' });
const trigger = (page: Page) => nav(page).getByRole('button', { name: 'Servidores' });
// Radix names the menu after its trigger.
const menu = (page: Page) => page.getByRole('menu', { name: 'Servidores' });

test('mouse · the top bar groups the server views and «Servidores» follows them', async ({ page }) => {
  await open(page, '/');
  // Esquema, Tareas, Registro, Servidores ▾, Destinos and Restaurar: no more server tabs.
  await expect(nav(page).getByRole('button')).toHaveText(['Esquema', 'Tareas', 'Registro', 'Servidores', 'Destinos', 'Restaurar']);
  await expect(trigger(page)).toHaveAttribute('aria-haspopup', 'menu');
  await expect(trigger(page)).not.toHaveAttribute('aria-current', 'page');

  await trigger(page).click();
  await expect(menu(page).getByRole('menuitem')).toHaveText(['Servidores', 'Git', 'Bases de datos', 'Contenedores', 'Explorador de ficheros…', 'Terminal…']);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/30x-servers-menu.png`, clip: { x: 0, y: 0, width: 900, height: 360 } });

  await menu(page).getByRole('menuitem', { name: 'Git' }).click();
  await expect(page).toHaveURL(/#\/git$/);
  await expect(menu(page)).toBeHidden();
  await expect(trigger(page)).toHaveAttribute('aria-current', 'page');
  // The sliding mark sits on the «Servidores» entry.
  const mark = trigger(page).locator('xpath=..').locator('[aria-hidden="true"].bg-accent');
  await expect(mark).toHaveCount(1);

  // The current view is checked in the submenu.
  await trigger(page).click();
  await expect(menu(page).getByRole('menuitem', { name: /^Git/ })).toHaveAttribute('aria-current', 'page');
  await expect(menu(page).getByRole('menuitem', { name: /^Git/ })).toHaveAccessibleName('Git (vista actual)');
  await menu(page).getByRole('menuitem', { name: 'Contenedores' }).click();
  await expect(page.getByTestId('containers-screen')).toBeVisible();

  // Back and forward walk the views; leaving them clears the mark.
  await nav(page).getByRole('button', { name: 'Tareas' }).click();
  await expect(trigger(page)).not.toHaveAttribute('aria-current', 'page');
  await page.goBack();
  await expect(page).toHaveURL(/#\/containers$/);
  await expect(trigger(page)).toHaveAttribute('aria-current', 'page');
  await page.goBack();
  await expect(page).toHaveURL(/#\/git$/);
  await page.goForward();
  await expect(page).toHaveURL(/#\/containers$/);

  // ⌘K still navigates to them.
  await page.keyboard.press('Meta+k');
  await page.getByRole('combobox').fill('bases de datos');
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/#\/databases/);
  await expect(trigger(page)).toHaveAttribute('aria-current', 'page');
});

test('keyboard · arrows, Enter and Escape', async ({ page }) => {
  await open(page, '/#/tasks');
  await trigger(page).focus();
  await page.keyboard.press('Enter');
  await expect(menu(page)).toBeVisible();
  await expect(menu(page).getByRole('menuitem', { name: 'Servidores' })).toBeFocused();
  // Radix settles the entry focus and moves it on the next tick: wait for each step (a person's
  // keystrokes are never this close together).
  await page.waitForTimeout(150);
  await page.keyboard.press('ArrowDown');
  await expect(menu(page).getByRole('menuitem', { name: 'Git' })).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(menu(page).getByRole('menuitem', { name: 'Bases de datos' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/#\/databases$/);
  await expect(trigger(page)).toHaveAttribute('aria-current', 'page');

  // Escape closes it and gives the focus back to «Servidores».
  await trigger(page).focus();
  await page.keyboard.press('ArrowDown');
  await expect(menu(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(menu(page)).toBeHidden();
  await expect(trigger(page)).toBeFocused();

  // The list of servers, from the keyboard too.
  await page.keyboard.press('Space');
  await expect(menu(page).getByRole('menuitem', { name: 'Servidores' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/#\/servers$/);
});

test('several servers · Terminal… and Explorador… ask for the server, the disabled ones with their reason', async ({ page }) => {
  await open(page, '/');
  await trigger(page).click();
  await menu(page).getByRole('menuitem', { name: 'Terminal…' }).click();
  const picker = page.getByRole('dialog', { name: 'Abrir terminal' });
  await expect(picker).toBeVisible();
  const list = picker.getByTestId('server-picker');
  await expect(list.getByRole('button', { name: /web-01/ })).toBeEnabled();
  // A server that cannot open a terminal is disabled, with the reason in text.
  const disabled = list.getByRole('button', { disabled: true });
  await expect(disabled.first()).toBeVisible();
  await expect(disabled.first()).toHaveAccessibleDescription(/.+/);
  // The first one that can is focused.
  await expect(list.getByRole('button', { disabled: false }).first()).toBeFocused();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/30x-server-picker-terminal.png` });
  await list.getByRole('button', { name: /web-01/ }).click();
  await expect(picker).toBeHidden();
  const terminal = page.getByRole('region', { name: 'Terminal' });
  await expect(terminal).toBeVisible();
  await expect(terminal.locator('.xterm-rows')).toContainText('@web-01');

  await trigger(page).click();
  await menu(page).getByRole('menuitem', { name: 'Explorador de ficheros…' }).click();
  const files = page.getByRole('dialog', { name: 'Explorar ficheros' });
  await expect(files).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/30x-server-picker-files.png` });
  // Escape dismisses it and the focus goes back to «Servidores».
  await page.keyboard.press('Escape');
  await expect(files).toBeHidden();
  await expect(trigger(page)).toBeFocused();

  await trigger(page).click();
  await menu(page).getByRole('menuitem', { name: 'Explorador de ficheros…' }).click();
  await files.getByTestId('server-picker').getByRole('button', { name: /web-01/ }).click();
  await expect(page.getByTestId('files-window')).toBeVisible();
});

test('one server · both tools open it straight away', async ({ page }) => {
  await open(page, '/?empty=1&localServer=1');
  await trigger(page).click();
  await menu(page).getByRole('menuitem', { name: 'Explorador de ficheros…' }).click();
  await expect(page.getByTestId('files-window')).toBeVisible();
  await expect(page.getByRole('dialog', { name: 'Explorar ficheros' })).toHaveCount(0);
  await page.getByTestId('files-window').getByRole('button', { name: 'Cerrar el explorador' }).click();
  await expect(page.getByTestId('files-window')).toBeHidden();

  await trigger(page).click();
  await menu(page).getByRole('menuitem', { name: 'Terminal…' }).click();
  await expect(page.getByRole('dialog', { name: 'Abrir terminal' })).toHaveCount(0);
  await expect(page.getByRole('region', { name: 'Terminal' })).toBeVisible();
});

test('light theme and reduced motion', async ({ page }) => {
  await open(page, '/#/git', { theme: 'light', reduced: true });
  await expect(trigger(page)).toHaveAttribute('aria-current', 'page');
  await trigger(page).click();
  await expect(menu(page)).toBeVisible();
  // With reduced motion the chevron does not turn.
  const chevron = trigger(page).locator('span[aria-hidden]').last();
  await expect(chevron).not.toHaveCSS('transform', /matrix\(-1/);
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/30x-servers-menu-light.png`, clip: { x: 0, y: 0, width: 900, height: 360 } });
  await menu(page).getByRole('menuitem', { name: 'Terminal…' }).click();
  await expect(page.getByRole('dialog', { name: 'Abrir terminal' })).toBeVisible();
  await page.waitForTimeout(200);
  await page.screenshot({ path: `${OUT}/30x-server-picker-light.png` });
});
