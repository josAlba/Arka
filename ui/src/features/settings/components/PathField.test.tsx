/** A path is saved once: Enter, then leaving the field, is one change. */
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { PathField } from './PathField';

afterEach(cleanup);

describe('PathField', () => {
  it('Enter and then blur commit the new path once', () => {
    const onCommit = vi.fn();
    render(<PathField id="p" value="~/ArkaBackups" onCommit={onCommit} />);
    const input = screen.getByRole('textbox');
    fireEvent.change(input, { target: { value: '/Volumes/Backup' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    // The stored value has not been refetched yet when the field loses focus.
    fireEvent.blur(input);
    expect(onCommit).toHaveBeenCalledTimes(1);
    expect(onCommit).toHaveBeenCalledWith('/Volumes/Backup');
  });
});
