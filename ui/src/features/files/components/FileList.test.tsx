/** The file list (issue #60): a huge folder only mounts the rows around the viewport. */
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FileEntryDto } from '@/lib/contracts-files';
import { FileList, type FileListProps } from './FileList';

const ENTRY_COUNT = 5_000;

function entries(count: number): FileEntryDto[] {
  return Array.from({ length: count }, (_, i) => {
    const name = `file-${String(i).padStart(5, '0')}.txt`;
    return { name, path: `/data/${name}`, kind: 'file', size: i, modifiedAt: '2026-01-01T00:00:00Z', mode: 0o644, owner: 'demo' };
  });
}

function props(overrides: Partial<FileListProps> = {}): FileListProps {
  return {
    dir: '/data',
    entries: entries(ENTRY_COUNT),
    view: 'list',
    selected: new Set<string>(),
    focused: null,
    dropDir: null,
    onSelect: vi.fn(),
    onFocus: vi.fn(),
    onOpen: vi.fn(),
    onQuickLook: vi.fn(),
    onDelete: vi.fn(),
    onRename: vi.fn(),
    onUp: vi.fn(),
    menu: () => [],
    ...overrides,
  };
}

beforeEach(() => {
  // jsdom has no layout: the virtualizer sees a 1200 × 600 scroll element.
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(DOMRect.fromRect({ width: 1200, height: 600 }));
  vi.spyOn(Element.prototype, 'clientHeight', 'get').mockReturnValue(600);
  vi.spyOn(Element.prototype, 'clientWidth', 'get').mockReturnValue(1200);
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('files · virtualized file list', () => {
  it('renders only a bounded window of a huge folder in list view', async () => {
    render(<FileList {...props()} />);
    await waitFor(() => expect(screen.getByTestId('entry-file-00000.txt')).toBeTruthy());
    const mounted = document.querySelectorAll('[data-path]');
    expect(mounted.length).toBeGreaterThan(0);
    expect(mounted.length).toBeLessThan(100);
    expect(screen.queryByTestId('entry-file-04999.txt')).toBeNull();
  });

  it('virtualizes grid rows with the computed column count', async () => {
    render(<FileList {...props({ view: 'grid' })} />);
    await waitFor(() => expect(document.querySelectorAll('[data-index]').length).toBeGreaterThan(0));
    const rows = document.querySelectorAll('[data-index]');
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThan(100);
    expect(document.querySelectorAll('[data-path]').length).toBeLessThan(1_000);
    expect(screen.queryByTestId('entry-file-04999.txt')).toBeNull();
  });
});
