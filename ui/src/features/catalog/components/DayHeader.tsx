/** Header of a day in the virtualized logs: "Hoy · jueves, 26 de noviembre — 9 copias · 3,1 GB". */
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { formatBytes } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { addDays, startOfDay } from '../model/days';
import type { LogRow } from '../model/rows';

export const DAY_HEADER_H = 44;

export function DayHeader({
  row,
  unit,
  floating = false,
}: {
  row: Extract<LogRow<unknown>, { kind: 'day' }>;
  unit: 'copies' | 'entries';
  floating?: boolean;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const today = startOfDay(now);
  const relative = row.day === today ? t('common.today') : row.day === addDays(today, -1) ? t('common.yesterday') : null;
  const date = new Intl.DateTimeFormat(locale, { weekday: 'long', day: 'numeric', month: 'long' }).format(row.day);
  return (
    <div
      role="presentation"
      className={cx(
        'flex items-end justify-between gap-4 px-4 pb-2',
        floating ? 'glass border-b border-border-1 bg-bg-0/80' : '',
      )}
      style={{ height: DAY_HEADER_H }}
    >
      <h3 className="flex items-baseline gap-2 text-sm">
        {relative && <span className="font-semibold text-fg-1">{relative}</span>}
        <span className={cx('first-letter:uppercase', relative ? 'text-fg-3' : 'font-semibold text-fg-1')}>{date}</span>
      </h3>
      <p className="num text-[11px] text-fg-3">
        <span className="font-sans">{unit === 'copies' ? t('catalog.day.copies', { count: row.count }) : t('catalog.day.entries', { count: row.count })}</span>
        {unit === 'copies' && row.bytes > 0 && <> · {formatBytes(row.bytes, locale)}</>}
      </p>
    </div>
  );
}
