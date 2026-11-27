import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { MOTION_KEY, reloadPreferences, usePreferences } from './preferences';
import { resolveReducedMotion, useMotionPreference } from './useMotionPreference';

function mockMatchMedia(reduce: boolean) {
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    writable: true,
    value: (query: string) => ({
      matches: query.includes('prefers-reduced-motion') ? reduce : false,
      media: query,
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }),
  });
}

afterEach(() => {
  localStorage.clear();
  reloadPreferences();
});

describe('resolveReducedMotion', () => {
  it('the app setting wins; "system" follows the OS', () => {
    expect(resolveReducedMotion('reduced', false)).toBe(true);
    expect(resolveReducedMotion('full', true)).toBe(false);
    expect(resolveReducedMotion('system', true)).toBe(true);
    expect(resolveReducedMotion('system', false)).toBe(false);
  });
});

describe('useMotionPreference', () => {
  it('follows prefers-reduced-motion by default', () => {
    mockMatchMedia(true);
    const { result } = renderHook(() => useMotionPreference());
    expect(result.current).toMatchObject({ reduced: true, systemReduced: true, setting: 'system' });
  });

  it('the in-app setting overrides the OS and is persisted', () => {
    mockMatchMedia(true);
    const { result } = renderHook(() => useMotionPreference());
    act(() => result.current.setSetting('full'));
    expect(result.current.reduced).toBe(false);
    expect(localStorage.getItem(MOTION_KEY)).toBe('full');

    mockMatchMedia(false);
    act(() => result.current.setSetting('reduced'));
    expect(result.current.reduced).toBe(true);
  });

  it('reads the stored setting on start', () => {
    mockMatchMedia(false);
    localStorage.setItem(MOTION_KEY, 'reduced');
    reloadPreferences();
    const { result } = renderHook(() => useMotionPreference());
    expect(result.current.reduced).toBe(true);
    expect(usePreferences.getState().motion).toBe('reduced');
  });
});
