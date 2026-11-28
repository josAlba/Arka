import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { useDismissOnOutside } from './useDismissOnOutside';

function Harness({ menu = false }: { menu?: boolean }) {
  const [open, setOpen] = useState(true);
  useDismissOnOutside(open, (t) => t.closest('[data-row]') !== null, () => setOpen(false));
  return (
    <div>
      <div data-row>
        <span>row</span>
      </div>
      <p>outside</p>
      <ol data-toaster>
        <li>toast</li>
      </ol>
      {menu && <div role="menu">menu item</div>}
      <output>{open ? 'open' : 'closed'}</output>
    </div>
  );
}

afterEach(cleanup);

describe('useDismissOnOutside', () => {
  it('keeps it open for clicks inside and on a toast', () => {
    render(<Harness />);
    fireEvent.pointerDown(screen.getByText('row'));
    fireEvent.pointerDown(screen.getByText('toast'));
    expect(screen.getByRole('status').textContent).toBe('open');
  });

  it('closes it on a click outside', () => {
    render(<Harness />);
    fireEvent.pointerDown(screen.getByText('outside'));
    expect(screen.getByRole('status').textContent).toBe('closed');
  });

  it('closes it with Escape', () => {
    render(<Harness />);
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByRole('status').textContent).toBe('closed');
  });

  it('leaves the click and Escape to an open menu or dialog of the row', () => {
    render(<Harness menu />);
    fireEvent.pointerDown(screen.getByText('outside'));
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByRole('status').textContent).toBe('open');
  });
});
