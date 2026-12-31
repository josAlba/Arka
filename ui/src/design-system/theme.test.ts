/**
 * Guards of the theme (`.claude/skills/arka-theme`): the tokens keep AA contrast and the views use
 * the tokens and the motion presets. If a check fails, use the token; add a new one only together
 * with the skill and the SDD (§14.5, §14.6).
 */
import { readFileSync, readdirSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';
import { applyMotionTokens, quick, reduced } from './motion';

const SRC = join(process.cwd(), 'src');
const css = readFileSync(join(SRC, 'design-system/tokens.css'), 'utf8');
const [darkCss = '', lightCss = ''] = css.split(":root[data-theme='light'] {");

function token(block: string, name: string): string {
  const value = new RegExp(`--${name}: (#[0-9a-f]{6});`).exec(block)?.[1];
  if (!value) throw new Error(`token --${name} not found`);
  return value;
}

type Rgb = [number, number, number];
const rgb = (hex: string): Rgb => [parseInt(hex.slice(1, 3), 16), parseInt(hex.slice(3, 5), 16), parseInt(hex.slice(5, 7), 16)];
const mix = (top: Rgb, bottom: Rgb, share: number): Rgb => [0, 1, 2].map((i) => (top[i] ?? 0) * share + (bottom[i] ?? 0) * (1 - share)) as Rgb; // three channels in, three out
function luminance(color: Rgb): number {
  const [r = 0, g = 0, b = 0] = color.map((c) => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a: Rgb, b: Rgb): number {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

describe.each([
  ['dark', darkCss],
  ['light', lightCss],
])('contrast · %s', (_theme, block) => {
  const surfaces = ['bg-0', 'bg-1', 'bg-2'].map((s) => rgb(token(block, s)));

  it.each(['fg-1', 'fg-2', 'fg-3', 'fg-ok', 'fg-warn', 'fg-err', 'fg-info'])('--%s is readable text on every surface', (name) => {
    for (const surface of surfaces) expect(contrast(rgb(token(block, name)), surface)).toBeGreaterThanOrEqual(4.5);
  });

  it.each([
    ['fg-ok', 'line-active'],
    ['fg-warn', 'line-warn'],
    ['fg-err', 'line-err'],
    ['fg-info', 'info'],
  ])('--%s is readable on its own tint', (text, fill) => {
    for (const surface of surfaces) expect(contrast(rgb(token(block, text)), mix(rgb(token(block, fill)), surface, 0.14))).toBeGreaterThanOrEqual(4.5);
  });

  it('the text of a primary and a danger button is readable', () => {
    const text = rgb(token(block, 'accent-fg'));
    for (const fill of ['accent', 'line-err']) expect(contrast(text, rgb(token(block, fill)))).toBeGreaterThanOrEqual(4.5);
  });
});

/** Sizes drawn inside the zoomed canvas (semantic zoom) or as part of a glyph. */
const CANVAS_SIZES = ['LowDetail.tsx', 'MacNode.tsx', 'DestinationIcon.tsx'];

const views = readdirSync(SRC, { recursive: true, encoding: 'utf8' })
  .filter((f) => f.endsWith('.tsx') && !f.endsWith('.test.tsx'))
  .map((f) => ({ file: relative(SRC, join(SRC, f)), text: readFileSync(join(SRC, f), 'utf8') }));

function offenders(pattern: RegExp, skip: readonly string[] = []): string[] {
  return views
    .filter((v) => !skip.some((s) => v.file.endsWith(s)))
    .flatMap((v) => v.text.split('\n').flatMap((line, i) => (pattern.test(line) ? [`${v.file}:${i + 1} ${pattern.exec(line)?.[0]}`] : [])));
}

describe('views use the theme', () => {
  it('no raw colours', () => {
    expect(offenders(/['"\s([]#[0-9a-fA-F]{6}\b|\b(rgba?|hsla?|oklch)\(\d/)).toEqual([]);
    expect(offenders(/\b(bg|text|border|ring|fill|stroke)-(red|green|blue|amber|yellow|emerald|gray|slate|zinc|neutral|white|black)\b/)).toEqual([]);
  });
  it('text sizes come from the scale', () => {
    expect(offenders(/text-\[[\d.]+px\]|\btext-base\b/, CANVAS_SIZES)).toEqual([]);
  });
  it('help text is never dimmed below AA', () => {
    expect(offenders(/\btext-fg-3\/\d+/)).toEqual([]);
  });
  it('CSS transitions use the presets', () => {
    expect(offenders(/\bduration-(\d+|\[)|transition: [^\n]*'[^']*\b\d+ms/)).toEqual([]);
  });
  it('loops are CSS classes that pause and respect reduced motion', () => {
    expect(offenders(/\banimate-(spin|pulse|ping|bounce)\b|repeat: ?Infinity/)).toEqual([]);
  });
  it('movement on hover needs full motion', () => {
    expect(offenders(/(?<![\w:-])(group-)?(hover|active):-?(scale|translate)-/)).toEqual([]);
  });
  it('the focus ring is the global one', () => {
    expect(offenders(/focus-visible:outline-(accent|info|2)\b/)).toEqual([]);
  });
});

describe('applyMotionTokens', () => {
  it('collapses the CSS transitions with reduced motion', () => {
    const root = document.createElement('div');
    applyMotionTokens(false, root);
    expect(root.style.getPropertyValue('--motion-quick')).toBe(`${quick.duration}s`);
    applyMotionTokens(true, root);
    for (const name of ['quick', 'smooth', 'draw', 'crossfade']) expect(root.style.getPropertyValue(`--motion-${name}`)).toBe(`${reduced.duration}s`);
    expect(root.style.getPropertyValue('--motion-instant')).toBe('0.09s');
  });
});
