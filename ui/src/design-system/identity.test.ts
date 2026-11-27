import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  ACCENT_HUE,
  ALLOWED_HUE_MAX,
  ALLOWED_HUE_MIN,
  BACKGROUNDS,
  MIN_CONTRAST,
  PALETTE,
  contrast,
  hueOf,
  identityTones,
  isReservedHue,
  nextIdentityColor,
  sameColor,
  shiftHue,
  type ThemeName,
} from './identity';

const THEMES: ThemeName[] = ['dark', 'light'];
const TONES = ['vivid', 'base', 'muted', 'faint'] as const;

/** Chroma proxy of a `#rrggbb`: spread between its channels (0 = grey). */
function spread(hex: string): number {
  const n = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  return Math.max(...n) - Math.min(...n);
}

function minContrast(hex: string, theme: ThemeName): number {
  return Math.min(...BACKGROUNDS[theme].map((bg) => contrast(hex, bg)));
}

describe('reserved hues (same table as the domain, Rust `Hue::shift`)', () => {
  it('reserves the reds and ambers', () => {
    for (const h of [0, 22, 44, 45, 84, 100, 109, 350, 359]) expect(isReservedHue(h), String(h)).toBe(true);
    for (const h of [110, ACCENT_HUE, 200, 300, 349]) expect(isReservedHue(h), String(h)).toBe(false);
  });

  it('shifts a reserved hue to the nearest allowed end', () => {
    const cases: [number, number, boolean][] = [
      [200, 200, false],
      [110, 110, false],
      [349, 349, false],
      [355, 349, true],
      [0, 349, true],
      [22, 349, true],
      [49, 349, true],
      [50, 110, true],
      [84, 110, true],
      [109, 110, true],
    ];
    for (const [raw, hue, shifted] of cases) expect(shiftHue(raw), String(raw)).toEqual({ hue, shifted });
    expect(shiftHue(-10)).toEqual({ hue: 349, shifted: true });
    expect(hueOf({ kind: 'custom', hue: 30 })).toBe(349);
    expect(hueOf(null)).toBe(ACCENT_HUE);
  });

  it('the palette is 12 allowed hues in order, at least 15° apart', () => {
    expect(PALETTE).toHaveLength(12);
    for (const p of PALETTE) expect(p.hue >= ALLOWED_HUE_MIN && p.hue <= ALLOWED_HUE_MAX).toBe(true);
    for (let i = 1; i < PALETTE.length; i++) expect((PALETTE[i]?.hue ?? 0) - (PALETTE[i - 1]?.hue ?? 0)).toBeGreaterThanOrEqual(15);
  });
});

describe('identityTones: AA contrast on --bg-0 and --bg-2', () => {
  for (const theme of THEMES) {
    it(`every palette tone, ${theme} theme`, () => {
      for (const p of PALETTE) {
        const tones = identityTones(p.color, theme);
        for (const tone of TONES) {
          expect(minContrast(tones[tone], theme), `${p.color} ${tone}`).toBeGreaterThanOrEqual(MIN_CONTRAST[tone]);
        }
      }
    });

    it(`a sample of free hues and the accent, ${theme} theme`, () => {
      for (let h = ALLOWED_HUE_MIN; h <= ALLOWED_HUE_MAX; h += 7) {
        const tones = identityTones(h, theme);
        for (const tone of TONES) expect(minContrast(tones[tone], theme), `${h}° ${tone}`).toBeGreaterThanOrEqual(MIN_CONTRAST[tone]);
      }
      const accent = identityTones(null, theme);
      for (const tone of TONES) expect(minContrast(accent[tone], theme)).toBeGreaterThanOrEqual(MIN_CONTRAST[tone]);
    });

    it(`vivid is the label tone (AA text) and nothing is grey, ${theme} theme`, () => {
      for (const p of PALETTE) {
        const tones = identityTones(p.hue, theme);
        expect(minContrast(tones.vivid, theme)).toBeGreaterThanOrEqual(4.5);
        // Grey is only for "disabled": the identity tones keep their colour.
        expect(spread(tones.vivid), p.color).toBeGreaterThan(70);
        expect(spread(tones.base), p.color).toBeGreaterThan(35);
        expect(spread(tones.muted), p.color).toBeGreaterThan(12);
        expect(spread(tones.faint), p.color).toBeGreaterThan(5);
        // The ink of the icon circle reads on its base.
        expect(contrast(tones.ink, tones.base)).toBeGreaterThanOrEqual(3);
      }
    });
  }

  it('the tonalities of a colour are distinct and ordered by intensity', () => {
    for (const theme of THEMES) {
      for (const p of PALETTE) {
        const t = identityTones(p.color, theme);
        expect(new Set([t.vivid, t.base, t.muted, t.faint]).size, `${theme} ${p.color}`).toBe(4);
        expect(spread(t.vivid)).toBeGreaterThan(spread(t.muted));
        expect(spread(t.base)).toBeGreaterThan(spread(t.faint));
      }
    }
  });

  it('accepts a hue, a palette tone or a colour, and shifts reserved hues', () => {
    expect(identityTones(255, 'dark')).toEqual(identityTones('identity-7', 'dark'));
    expect(identityTones({ kind: 'palette', color: 'identity-7' }, 'dark')).toEqual(identityTones(255, 'dark'));
    expect(identityTones(20, 'light')).toEqual(identityTones(349, 'light'));
    expect(identityTones(200, 'dark').glow).toMatch(/^#[0-9a-f]{8}$/);
  });
});

describe('palette helpers', () => {
  it('suggests the first unused tone for a new group', () => {
    const first = nextIdentityColor([]);
    expect(first).toEqual({ kind: 'palette', color: 'identity-8' });
    const second = nextIdentityColor([{ identity: { color: first } }]);
    expect(sameColor(first, second)).toBe(false);
  });

  it('compares colours', () => {
    expect(sameColor({ kind: 'custom', hue: 20 }, { kind: 'custom', hue: 349 })).toBe(true);
    expect(sameColor(null, undefined)).toBe(true);
    expect(sameColor({ kind: 'palette', color: 'identity-1' }, { kind: 'custom', hue: 128 })).toBe(false);
  });
});

describe('tokens.css', () => {
  it('declares --identity-1…12 as the base tones of both themes', () => {
    const css = readFileSync(resolve(__dirname, 'tokens.css'), 'utf8');
    const [dark, light] = css.split(":root[data-theme='light']");
    for (const [theme, block] of [
      ['dark', dark],
      ['light', light],
    ] as const) {
      PALETTE.forEach((p, i) => {
        const match = new RegExp(`--identity-${i + 1}: (#[0-9a-f]{6})`).exec(block ?? '');
        expect(match?.[1], `${theme} ${p.color}`).toBe(identityTones(p.color, theme).base);
      });
    }
    expect(css).not.toMatch(/--group-\d/);
  });
});
