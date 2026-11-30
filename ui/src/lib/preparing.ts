/** How the live progress of Preparing is told (SDD §10.4): its step and what the walk found. */
import type { TFunction } from 'i18next';
import type { RunProgressDto } from './contracts';
import { formatBytes, formatNumber } from './format';

/** Preparing has no known end: the bars are indeterminate and no percentage is shown. */
export function isPreparing(p: Pick<RunProgressDto, 'phase'>): boolean {
  return p.phase === 'preparing';
}

/** `/root/www/shop/img/p/1/2/3` → `/root/www/…/p/1/2/3`: keeps both ends of a long path. */
export function shortenMiddle(path: string, max = 48): string {
  if (path.length <= max) return path;
  const keep = max - 1;
  const head = Math.ceil(keep / 3);
  const tail = keep - head;
  return `${path.slice(0, head)}…${path.slice(path.length - tail)}`;
}

/** "Recorriendo el origen", or the phase name when the backend says no step. */
export function preparingLabel(t: TFunction, p: Pick<RunProgressDto, 'phase' | 'step'>): string {
  return p.step ? t(`preparingStep.${p.step}`) : t(`phase.${p.phase}`);
}

/** "12 340 ficheros · 1,2 GB" once the source is being walked (files sources only). */
export function preparingFound(t: TFunction, p: RunProgressDto, locale: string): string | undefined {
  if (p.foundBytes === undefined) return undefined;
  return t('preparingFound', {
    count: p.itemsDone,
    files: formatNumber(p.itemsDone, locale),
    size: formatBytes(p.foundBytes, locale),
  });
}

/** The folder being read, shortened by the middle (only while walking). */
export function preparingFolder(p: RunProgressDto, max = 48): string | undefined {
  return p.step === 'listing' && p.currentItem ? shortenMiddle(p.currentItem, max) : undefined;
}

/** One line for compact places: "Recorriendo el origen · 12 340 ficheros · 1,2 GB". */
export function preparingSummary(t: TFunction, p: RunProgressDto, locale: string): string {
  const found = preparingFound(t, p, locale);
  return found ? `${preparingLabel(t, p)} · ${found}` : preparingLabel(t, p);
}
