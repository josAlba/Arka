import { afterEach, describe, expect, it } from 'vitest';
import { isAppVisible, setAppVisible, subscribeAppVisibility } from './visibility';

afterEach(() => setAppVisible(true));

describe('app visibility', () => {
  it('notifies subscribers only when the value changes', () => {
    const seen: boolean[] = [];
    const off = subscribeAppVisibility((visible) => seen.push(visible));
    setAppVisible(false);
    setAppVisible(false);
    setAppVisible(true);
    off();
    expect(seen).toEqual([false, true]);
    expect(isAppVisible()).toBe(true);
  });

  it('marks the document as hidden for the CSS loops', () => {
    setAppVisible(false);
    expect(document.documentElement.dataset.hidden).toBe('true');
    setAppVisible(true);
    expect(document.documentElement.dataset.hidden).toBe('false');
  });
});
