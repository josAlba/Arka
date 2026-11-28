/**
 * The version index views against the mock backend: the report (tabs, lazy tree, HTML export,
 * a version from before the index), the search across versions and the comparison.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import type { VersionDto } from '@/lib/contracts';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, type MockBackend } from '@/lib/mock';
import { useCatalogUi } from '../../store';
import { VersionIndexHost } from './VersionIndexHost';

let mock: MockBackend;

beforeEach(() => {
  mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 } });
  setBackend(mock);
});

afterEach(() => {
  cleanup();
  act(() => {
    useCatalogUi.setState({ reportVersionId: null, reportTab: 'summary', fileSearch: null, compareFrom: null });
  });
  setBackend(null);
  vi.restoreAllMocks();
});

function versions(planId: string): VersionDto[] {
  return mock.engine.planDetail(planId, Date.now()).versions.filter((v) => v.status === 'available');
}

function renderHost() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <VersionIndexHost />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('version report', () => {
  it('shows the summary, opens folders lazily and exports the HTML', async () => {
    const v = versions('plan-www')[0];
    if (!v) throw new Error('no version');
    const listFiles = vi.spyOn(mock, 'listVersionFiles');
    const create = vi.fn(() => 'blob:report');
    const revoke = vi.fn();
    Object.assign(URL, { createObjectURL: create, revokeObjectURL: revoke });
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    act(() => useCatalogUi.getState().openReport(v.id));
    renderHost();

    const dialog = await screen.findByRole('dialog', { name: 'Informe · /var/www (SFTP)' });
    expect(within(dialog).getByTestId('report-cards').textContent).toContain(v.contents);
    expect(within(dialog).getByRole('region', { name: 'Árbol de ficheros' })).toBeTruthy();

    fireEvent.click(within(dialog).getByRole('tab', { name: 'Ficheros' }));
    const open = await within(dialog).findByRole('button', { name: 'Abrir shop' });
    expect(within(dialog).getByTestId('no-dates-hint').textContent).toContain('SFTP');
    expect(listFiles).toHaveBeenCalledTimes(1);
    fireEvent.click(open);
    await within(dialog).findByRole('button', { name: 'Abrir vendor' });
    expect(listFiles).toHaveBeenLastCalledWith(v.id, 'shop');
    const env = dialog.querySelector('[data-entry="shop/.env"]');
    expect(env?.textContent).toContain('rw-------');
    expect(env?.textContent).toContain('www-data:www-data');

    fireEvent.click(within(dialog).getByRole('button', { name: 'Exportar HTML' }));
    await waitFor(() => expect(click).toHaveBeenCalled());
    expect(create).toHaveBeenCalledTimes(1);
  });

  it('a version from before the index shows the summary and a friendly note', async () => {
    const old = versions('plan-api').at(-1);
    if (!old) throw new Error('no version');
    act(() => useCatalogUi.getState().openReport(old.id));
    renderHost();
    const dialog = await screen.findByRole('dialog', { name: /^Informe · api_prod/ });
    expect(within(dialog).getByText('Esta versión es anterior al índice')).toBeTruthy();
    expect(within(dialog).getByTestId('report-cards')).toBeTruthy();
    fireEvent.click(within(dialog).getByRole('tab', { name: 'Tablas' }));
    expect(await within(dialog).findByText('Esta versión es anterior al índice')).toBeTruthy();
  });

  it('a database version lists its tables, sortable, with the CREATE on demand', async () => {
    const v = versions('plan-shop')[0];
    if (!v) throw new Error('no version');
    act(() => useCatalogUi.getState().openReport(v.id, 'tables'));
    renderHost();
    const dialog = await screen.findByRole('dialog', { name: 'Informe · shop (MySQL)' });
    const table = await within(dialog).findByRole('table', { name: 'Tablas de la copia' });
    fireEvent.click(within(table).getByRole('button', { name: 'Ordenar por Tabla' }));
    const names = [...table.querySelectorAll('[data-table]')].map((r) => r.getAttribute('data-table') ?? '');
    expect(names.length).toBeGreaterThan(10);
    expect(names).toEqual([...names].sort((x, y) => x.localeCompare(y)));
    fireEvent.click(within(table).getByRole('button', { name: 'Ver CREATE TABLE de orders' }));
    expect((await within(table).findByTestId('create-sql')).textContent).toContain('CREATE TABLE `orders`');
    expect(within(dialog).getByRole('region', { name: 'Vistas, rutinas, triggers y eventos' }).textContent).toContain('v_daily_totals');
  });
});

describe('search across versions', () => {
  it('groups matches by version and draws a timeline with the changes', async () => {
    act(() => useCatalogUi.getState().openFileSearch({ planId: 'plan-www', planName: '/var/www (SFTP)' }));
    renderHost();
    const dialog = await screen.findByRole('dialog', { name: 'Buscar un fichero en todas las versiones' });
    expect(within(dialog).getByText(/Escribe parte de una ruta/)).toBeTruthy();
    fireEvent.change(within(dialog).getByRole('searchbox', { name: 'Ruta o nombre del fichero' }), { target: { value: 'wp-config' } });
    const results = await within(dialog).findByTestId('search-results', {}, { timeout: 3_000 });
    const groups = results.querySelectorAll('[data-search-group]');
    expect(groups.length).toBeGreaterThan(3);
    const timeline = results.querySelector('[data-timeline="blog/wp-config.php"]');
    expect(timeline?.querySelectorAll('[data-changed="true"]').length).toBeGreaterThan(1);
    expect(results.querySelectorAll('[data-match-changed="true"]').length).toBeGreaterThan(0);
  });

  it('flags an invalid pattern instead of searching', async () => {
    const search = vi.spyOn(mock, 'searchFiles');
    act(() => useCatalogUi.getState().openFileSearch({}));
    renderHost();
    const dialog = await screen.findByRole('dialog', { name: 'Buscar un fichero en todas las versiones' });
    fireEvent.click(within(dialog).getByRole('radio', { name: 'Patrón' }));
    fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: '*.{php' } });
    expect(await within(dialog).findByText('El patrón tiene llaves sin cerrar')).toBeTruthy();
    expect(search).not.toHaveBeenCalled();
  });
});

describe('compare', () => {
  it('compares with the previous version by default: counters and the changed files', async () => {
    const vs = versions('plan-www');
    const from = vs[0];
    if (!from) throw new Error('no version');
    const compare = vi.spyOn(mock, 'compareVersions');
    act(() => useCatalogUi.getState().openCompare(from));
    renderHost();
    const dialog = await screen.findByRole('dialog', { name: 'Comparar versiones' });
    const comparison = await within(dialog).findByTestId('comparison', {}, { timeout: 3_000 });
    expect(compare.mock.calls[0]?.[0]).toMatchObject({ a: from.id, b: vs[1]?.id });
    const modified = Number(comparison.querySelector('[data-counter="modified"]')?.getAttribute('data-value'));
    expect(modified).toBeGreaterThan(0);
    expect(within(comparison).getByTestId('diff-files').querySelectorAll('[data-diff]').length).toBeGreaterThan(0);

    // Further back: something was added; the filter asks the backend for that kind only.
    fireEvent.change(within(dialog).getByRole('combobox', { name: 'Comparar con' }), { target: { value: vs[5]?.id } });
    await waitFor(() => expect(Number(dialog.querySelector('[data-counter="added"]')?.getAttribute('data-value'))).toBeGreaterThan(0));
    fireEvent.click(within(dialog).getByRole('radio', { name: /^Añadidos/ }));
    await waitFor(() => expect(compare.mock.calls.at(-1)?.[0]).toMatchObject({ change: 'added', page: { offset: 0 } }));
    await waitFor(() => {
      const rows = [...dialog.querySelectorAll('[data-diff]')];
      expect(rows.length).toBeGreaterThan(0);
      expect(rows.every((r) => r.getAttribute('data-diff') === 'added')).toBe(true);
    });
  });

  it('database versions count tables', async () => {
    const from = versions('plan-shop')[0];
    if (!from) throw new Error('no version');
    act(() => useCatalogUi.getState().openCompare(from));
    renderHost();
    const dialog = await screen.findByRole('dialog', { name: 'Comparar versiones' });
    expect(await within(dialog).findByText('Tablas cambiadas', {}, { timeout: 3_000 })).toBeTruthy();
    expect(within(dialog).getByTestId('diff-tables').querySelectorAll('[data-table-diff]').length).toBeGreaterThan(0);
  });
});
