/** Semantic tones shared by badges, borders and halos. Values are token names. */
export type Tone = 'ok' | 'warn' | 'err' | 'off' | 'info' | 'neutral';

/** Fills, strokes and dots. For text and icons use `TONE_TEXT`. */
export const TONE_COLOR: Record<Tone, string> = {
  ok: 'var(--line-active)',
  warn: 'var(--line-warn)',
  err: 'var(--line-err)',
  off: 'var(--fg-3)',
  info: 'var(--info)',
  neutral: 'var(--fg-2)',
};

/** The same tones as text or icons: AA on every surface and on their own tint (light theme too). */
export const TONE_TEXT: Record<Tone, string> = {
  ok: 'var(--fg-ok)',
  warn: 'var(--fg-warn)',
  err: 'var(--fg-err)',
  off: 'var(--fg-3)',
  info: 'var(--fg-info)',
  neutral: 'var(--fg-2)',
};

export const TONE_TINT: Record<Tone, string> = {
  ok: 'var(--tint-ok)',
  warn: 'var(--tint-warn)',
  err: 'var(--tint-err)',
  off: 'var(--tint-off)',
  info: 'var(--tint-info)',
  neutral: 'var(--surface-hover)',
};

export const TONE_HALO: Record<Tone, string> = {
  ok: 'var(--halo-ok)',
  warn: 'var(--halo-warn)',
  err: 'var(--halo-err)',
  off: 'transparent',
  info: 'var(--tint-info)',
  neutral: 'transparent',
};
