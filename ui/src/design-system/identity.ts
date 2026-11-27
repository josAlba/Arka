/**
 * Identity colours of servers and groups — SDD §6.10.1, §14.3 "Color de identidad y
 * tonalidad de estado", §14.5 (`--identity-1` … `--identity-12`).
 *
 * A colour is only a HUE (OKLCH degrees). Lightness and chroma are fixed here, per tone and
 * per theme, so any hue keeps the contrast and the state tonalities of the schematic lines:
 *
 * | Tone    | Used for                                       | Contrast guaranteed (bg-0 and bg-2) |
 * |---------|------------------------------------------------|-------------------------------------|
 * | `vivid` | copying / restoring line, particles, live label | ≥ 4.5:1 (AA text)                  |
 * | `glow`  | halo of a copying line (translucent `vivid`)    | — (decoration)                     |
 * | `base`  | healthy and pending lines, icon circle, borders | ≥ 3:1 (AA graphics)                |
 * | `muted` | warning and error lines                         | ≥ 3:1 (AA graphics)                |
 * | `faint` | offline lines (very low lightness/chroma)       | ≥ 3:1 (AA graphics)                |
 *
 * Grey is never an identity tone: it is reserved for "disabled" (`--line-off`). Red and
 * amber are reserved for the badges (✕, ⚠): the hues that would be confused with them shift
 * to the nearest allowed hue — the same rule as the domain (`IdentityColor`, Rust):
 * reserved arc `[350°, 110°)`, allowed `[110°, 349°]`, split at 50°.
 *
 * Pure functions (no DOM): OKLCH → OKLab → linear sRGB (Björn Ottosson), chroma reduced
 * until the colour fits in sRGB, then lightness nudged until the contrast holds.
 */
import type { IdentityColor, IdentityDto, PaletteColor } from '@/lib/contracts';

export type ThemeName = 'dark' | 'light';

// --- Hues ------------------------------------------------------------------------------------

export const ALLOWED_HUE_MIN = 110;
export const ALLOWED_HUE_MAX = 349;
const RESERVED_SPLIT = 50;
/** Hue of the app accent (`--accent`, emerald): whatever has no colour. */
export const ACCENT_HUE = 163;

/** The 12 identity tones, in hue order (same values as `PaletteColor::hue` in Rust). */
export const PALETTE: readonly { color: PaletteColor; hue: number }[] = [
  { color: 'identity-1', hue: 128 },
  { color: 'identity-2', hue: 150 },
  { color: 'identity-3', hue: 170 },
  { color: 'identity-4', hue: 190 },
  { color: 'identity-5', hue: 210 },
  { color: 'identity-6', hue: 232 },
  { color: 'identity-7', hue: 255 },
  { color: 'identity-8', hue: 275 },
  { color: 'identity-9', hue: 295 },
  { color: 'identity-10', hue: 312 },
  { color: 'identity-11', hue: 328 },
  { color: 'identity-12', hue: 345 },
];

export const PALETTE_COLORS: readonly PaletteColor[] = PALETTE.map((p) => p.color);

/** Order in which new groups pick their colour (jumps around the wheel). */
const CYCLE: readonly PaletteColor[] = [
  'identity-8',
  'identity-11',
  'identity-5',
  'identity-2',
  'identity-9',
  'identity-6',
  'identity-12',
  'identity-3',
  'identity-7',
  'identity-10',
  'identity-4',
  'identity-1',
];

export function paletteHue(color: PaletteColor): number {
  return PALETTE.find((p) => p.color === color)?.hue ?? ACCENT_HUE;
}

/** `true` for the red and amber zones. */
export function isReservedHue(hue: number): boolean {
  const h = normalizeHue(hue);
  return !(h >= ALLOWED_HUE_MIN && h <= ALLOWED_HUE_MAX);
}

/** The hue moved out of the reserved zones (what the backend will store). */
export function shiftHue(hue: number): { hue: number; shifted: boolean } {
  const h = Math.round(normalizeHue(hue)) % 360;
  if (!isReservedHue(h)) return { hue: h, shifted: false };
  const target = h >= RESERVED_SPLIT && h < ALLOWED_HUE_MIN ? ALLOWED_HUE_MIN : ALLOWED_HUE_MAX;
  return { hue: target, shifted: true };
}

function normalizeHue(hue: number): number {
  return ((hue % 360) + 360) % 360;
}

/** The hue a colour paints with. */
export function hueOf(color: IdentityColor | null | undefined): number {
  if (!color) return ACCENT_HUE;
  return color.kind === 'palette' ? paletteHue(color.color) : shiftHue(color.hue).hue;
}

/** Suggested colour of a new group: the first unused tone, in the cycle order. */
export function nextIdentityColor(existing: readonly { identity: Pick<IdentityDto, 'color'> }[]): IdentityColor {
  const used = new Set(existing.map((g) => (g.identity.color?.kind === 'palette' ? g.identity.color.color : null)));
  const color = CYCLE.find((c) => !used.has(c)) ?? CYCLE[existing.length % CYCLE.length] ?? 'identity-8';
  return { kind: 'palette', color };
}

export function sameColor(a: IdentityColor | null | undefined, b: IdentityColor | null | undefined): boolean {
  if (!a || !b) return !a && !b;
  if (a.kind === 'palette' && b.kind === 'palette') return a.color === b.color;
  if (a.kind === 'custom' && b.kind === 'custom') return shiftHue(a.hue).hue === shiftHue(b.hue).hue;
  return false;
}

// --- Colour math -------------------------------------------------------------------------------

type Rgb = [number, number, number];

/** Background of each theme the tones must contrast with (`--bg-0`, `--bg-2`). */
export const BACKGROUNDS: Record<ThemeName, readonly string[]> = {
  dark: ['#0a0d12', '#161b24'],
  light: ['#f5f6f8', '#ffffff'],
};

/** Linear sRGB (unclamped) of an OKLCH colour. */
function oklchToLinear(l: number, c: number, hDeg: number): Rgb {
  const h = (hDeg * Math.PI) / 180;
  const a = c * Math.cos(h);
  const b = c * Math.sin(h);
  const l_ = l + 0.3963377774 * a + 0.2158037573 * b;
  const m_ = l - 0.1055613458 * a - 0.0638541728 * b;
  const s_ = l - 0.0894841775 * a - 1.291485548 * b;
  const L = l_ ** 3;
  const M = m_ ** 3;
  const S = s_ ** 3;
  return [
    4.0767416621 * L - 3.3077115913 * M + 0.2309699292 * S,
    -1.2684380046 * L + 2.6097574011 * M - 0.3413193965 * S,
    -0.0041960863 * L - 0.7034186147 * M + 1.707614701 * S,
  ];
}

const inGamut = (rgb: Rgb) => rgb.every((v) => v >= -1e-4 && v <= 1 + 1e-4);

function encode(v: number): number {
  const x = Math.min(1, Math.max(0, v));
  return x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055;
}

function decode(v: number): number {
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
}

/** The OKLCH colour, with its chroma reduced until it fits in sRGB. Linear RGB. */
function fit(l: number, c: number, h: number): Rgb {
  let lo = 0;
  let hi = c;
  let best = oklchToLinear(l, 0, h);
  if (inGamut(oklchToLinear(l, c, h))) return oklchToLinear(l, c, h);
  for (let i = 0; i < 18; i++) {
    const mid = (lo + hi) / 2;
    const rgb = oklchToLinear(l, mid, h);
    if (inGamut(rgb)) {
      best = rgb;
      lo = mid;
    } else {
      hi = mid;
    }
  }
  return best;
}

function toHex(linear: Rgb): string {
  return `#${linear
    .map((v) =>
      Math.round(encode(v) * 255)
        .toString(16)
        .padStart(2, '0'),
    )
    .join('')}`;
}

function hexToLinear(hex: string): Rgb {
  const n = hex.replace('#', '');
  return [0, 2, 4].map((i) => decode(parseInt(n.slice(i, i + 2), 16) / 255)) as Rgb;
}

/** WCAG relative luminance of a `#rrggbb` colour. */
export function luminance(hex: string): number {
  const [r, g, b] = hexToLinear(hex);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG contrast ratio of two `#rrggbb` colours. */
export function contrast(a: string, b: string): number {
  const la = luminance(a);
  const lb = luminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

// --- Tones -------------------------------------------------------------------------------------

export interface IdentityTones {
  /** Copying/restoring line, particles, live label. */
  vivid: string;
  /** Translucent `vivid`: the halo of a copying line and of the particles. */
  glow: string;
  /** Healthy/pending line, icon circle, the state border of the nodes. */
  base: string;
  /** Warning/error line. */
  muted: string;
  /** Offline line (very low lightness). */
  faint: string;
  /** Very light wash of `base` (backgrounds of containers and chips). */
  tint: string;
  /** Halo of a node (translucent `base`). */
  halo: string;
  /** Text/icon colour on top of `base` (the icon circle). */
  ink: string;
}

type ToneName = 'vivid' | 'base' | 'muted' | 'faint';

/** Target lightness/chroma per tone and theme, and the contrast each must keep. */
const SPEC: Record<ThemeName, Record<ToneName, { l: number; c: number; min: number }>> = {
  dark: {
    vivid: { l: 0.8, c: 0.2, min: 4.5 },
    base: { l: 0.71, c: 0.12, min: 3 },
    muted: { l: 0.6, c: 0.065, min: 3 },
    faint: { l: 0.5, c: 0.035, min: 3 },
  },
  light: {
    vivid: { l: 0.52, c: 0.23, min: 4.5 },
    base: { l: 0.6, c: 0.14, min: 3 },
    muted: { l: 0.64, c: 0.065, min: 3 },
    faint: { l: 0.68, c: 0.035, min: 3 },
  },
};

/** Minimum contrast of each tone (for the tests and the docs). */
export const MIN_CONTRAST: Record<ToneName, number> = { vivid: 4.5, base: 3, muted: 3, faint: 3 };

function tone(theme: ThemeName, name: ToneName, hue: number): string {
  const { l, c, min } = SPEC[theme][name];
  const step = theme === 'dark' ? 0.01 : -0.01;
  let lightness = l;
  let hex = toHex(fit(lightness, c, hue));
  // Nudge lightness (away from the background) until every background keeps the contrast.
  for (let i = 0; i < 60 && BACKGROUNDS[theme].some((bg) => contrast(hex, bg) < min); i++) {
    lightness += step;
    hex = toHex(fit(lightness, c, hue));
  }
  return hex;
}

function alpha(hex: string, a: number): string {
  return `${hex}${Math.round(a * 255)
    .toString(16)
    .padStart(2, '0')}`;
}

const cache = new Map<string, IdentityTones>();

/**
 * The tonalities of an identity colour for a theme. Accepts a hue, a palette tone or an
 * `IdentityColor` (`null` = the app accent). Pure and memoised.
 */
export function identityTones(input: number | PaletteColor | IdentityColor | null | undefined, theme: ThemeName): IdentityTones {
  const hue = typeof input === 'number' ? shiftHue(input).hue : typeof input === 'string' ? paletteHue(input) : hueOf(input);
  const key = `${theme}:${hue}`;
  const hit = cache.get(key);
  if (hit) return hit;
  const vivid = tone(theme, 'vivid', hue);
  const base = tone(theme, 'base', hue);
  const tones: IdentityTones = {
    vivid,
    glow: alpha(vivid, theme === 'dark' ? 0.42 : 0.3),
    base,
    muted: tone(theme, 'muted', hue),
    faint: tone(theme, 'faint', hue),
    tint: alpha(base, theme === 'dark' ? 0.07 : 0.06),
    halo: alpha(base, theme === 'dark' ? 0.3 : 0.24),
    ink: contrast(base, '#0a0d12') >= contrast(base, '#ffffff') ? '#0a0d12' : '#ffffff',
  };
  cache.set(key, tones);
  return tones;
}

/** Tones of a resolved identity (the hue the backend already resolved). */
export function tonesOf(identity: Pick<IdentityDto, 'hue'> | null | undefined, theme: ThemeName): IdentityTones {
  return identityTones(identity?.hue ?? ACCENT_HUE, theme);
}

/** CSS custom properties with the tones (`--id-vivid`, `--id-base`…) for a subtree. */
export function identityVars(tones: IdentityTones): Record<`--id-${keyof IdentityTones}`, string> {
  return {
    '--id-vivid': tones.vivid,
    '--id-glow': tones.glow,
    '--id-base': tones.base,
    '--id-muted': tones.muted,
    '--id-faint': tones.faint,
    '--id-tint': tones.tint,
    '--id-halo': tones.halo,
    '--id-ink': tones.ink,
  };
}
