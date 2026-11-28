/** Short texts of a restore item (cards, Gantt, dock). Pure. */
import type { TFunction } from 'i18next';
import type { RestoreItemDto, RestoreTargetDto } from '@/lib/contracts';

/** "shop" out of the task name "shop (MySQL)". */
export function itemTitle(item: Pick<RestoreItemDto, 'planName'>): string {
  return item.planName.replace(/\s*\([^)]*\)\s*$/, '') || item.planName;
}

/** Where an item writes: "→ shop_restaurada_20261126 · web-01", "→ web-01:/var/www", "→ /Users/…". */
export function targetText(t: TFunction, target: RestoreTargetDto): string {
  const where =
    target.kind === 'database' ? `${target.database} · ${target.serverName}` : target.kind === 'serverFiles' ? `${target.serverName}:${target.root}` : target.path;
  return t('restore.job.to', { where });
}
