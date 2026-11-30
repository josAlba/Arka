/**
 * "Incremental": the mark of an incremental task or version (ADR-013) in the Registro, the
 * schematic and the Tasks list. Never colour alone: an icon and a text (or its `aria-label`
 * when only the icon fits).
 */
import { Layers } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';

export function IncrementalBadge({
  title,
  iconOnly = false,
  className,
  testId = 'incremental-badge',
}: {
  /** The tooltip (the default: what an incremental task does). */
  title?: string;
  /** Narrow places (a schematic node): the icon with its label for assistive technology. */
  iconOnly?: boolean;
  className?: string;
  testId?: string;
}) {
  const { t } = useTranslation('incremental');
  const label = t('badge.label');
  return (
    <span
      role="img"
      aria-label={t('badge.aria')}
      title={title ?? t('badge.task')}
      data-testid={testId}
      className={cx(
        'inline-flex shrink-0 items-center gap-1 rounded-full text-[11px] font-medium leading-none text-info',
        iconOnly ? 'size-5 justify-center bg-[var(--tint-info)]' : 'h-5 bg-[var(--tint-info)] px-1.5',
        className,
      )}
    >
      <Layers size={11} aria-hidden />
      {!iconOnly && <span aria-hidden>{label}</span>}
    </span>
  );
}
