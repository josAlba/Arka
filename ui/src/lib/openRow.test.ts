import { describe, expect, it } from 'vitest';
import { opensDetail } from './openRow';

function row(): { row: HTMLElement; text: HTMLElement; button: HTMLElement; icon: HTMLElement; outside: HTMLElement } {
  const r = document.createElement('div');
  r.innerHTML = '<span id="text">shop</span><button id="btn"><svg id="icon"></svg></button>';
  const outside = document.createElement('div');
  outside.setAttribute('role', 'menuitem');
  document.body.append(r, outside);
  return {
    row: r,
    text: r.querySelector<HTMLElement>('#text')!,
    button: r.querySelector<HTMLElement>('#btn')!,
    icon: r.querySelector<HTMLElement>('#icon')!,
    outside,
  };
}

describe('opensDetail', () => {
  it('opens from the text of the row, not from its controls', () => {
    const { row: r, text, button, icon } = row();
    expect(opensDetail(r, text)).toBe(true);
    expect(opensDetail(r, r)).toBe(true);
    expect(opensDetail(r, button)).toBe(false);
    expect(opensDetail(r, icon)).toBe(false);
  });

  it('ignores clicks that bubble from a portal (the ⋯ menu)', () => {
    const { row: r, outside } = row();
    expect(opensDetail(r, outside)).toBe(false);
    expect(opensDetail(r, null)).toBe(false);
  });
});
