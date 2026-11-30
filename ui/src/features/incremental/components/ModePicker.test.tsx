/**
 * The backup mode of the task wizard (ADR-013, SDD §14.4): zip by default, the incremental mode
 * recommended for a large source but never selected by itself, and what changing it implies.
 */
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import type { BackupOptionsDto } from '@/lib/contracts';
import { ModePicker } from './ModePicker';

afterEach(cleanup);

const BASE: BackupOptionsDto = { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 };

function Harness({ bytes, files, original, initial = BASE }: { bytes?: number; files?: number; original?: 'zip' | 'dedup'; initial?: BackupOptionsDto }) {
  const [options, setOptions] = useState(initial);
  return (
    <>
      <ModePicker options={options} onChange={(o) => setOptions((x) => ({ ...x, ...o }))} sourceBytes={bytes} sourceFiles={files} {...(original ? { original } : {})} />
      <output data-testid="options">{JSON.stringify(options)}</output>
    </>
  );
}

const options = () => JSON.parse(screen.getByTestId('options').textContent ?? '{}') as BackupOptionsDto;

describe('ModePicker', () => {
  it('recommends the incremental mode for a large source without selecting it', () => {
    render(<Harness bytes={48e9} files={9_000} />);
    expect(screen.getByTestId('mode-zip').getAttribute('aria-checked')).toBe('true');
    expect(screen.getByTestId('mode-dedup').getAttribute('aria-checked')).toBe('false');
    expect(screen.getByTestId('mode-recommended').textContent).toBe('Recomendada para este origen');
    expect(screen.getByTestId('mode-estimate').textContent).toMatch(/Con 30 versiones/);
    expect(options().format).toBeUndefined();
  });

  it('does not recommend it for a small source', () => {
    render(<Harness bytes={200e6} files={400} />);
    expect(screen.queryByTestId('mode-recommended')).toBeNull();
    expect(screen.queryByTestId('mode-estimate')).toBeNull();
  });

  it('chooses the incremental mode with its full read every 30 days, and back to zip', () => {
    render(<Harness bytes={48e9} />);
    fireEvent.click(screen.getByTestId('mode-dedup'));
    expect(options()).toMatchObject({ format: 'dedup', fullReadEveryDays: 30 });
    expect(screen.getByText('Leer todos los ficheros cada')).toBeTruthy();
    fireEvent.click(screen.getByTestId('mode-zip'));
    expect(options().format).toBe('zip');
    expect(options().fullReadEveryDays).toBeUndefined();
  });

  it('says what changing the mode of an existing task implies', () => {
    render(<Harness original="zip" initial={{ ...BASE, format: 'zip' }} />);
    expect(screen.queryByTestId('mode-change-note')).toBeNull();
    fireEvent.click(screen.getByTestId('mode-dedup'));
    expect(screen.getByTestId('mode-change-note').textContent).toMatch(/solo afecta a las copias siguientes.*leerá y guardará todo el origen una vez/);
  });
});
