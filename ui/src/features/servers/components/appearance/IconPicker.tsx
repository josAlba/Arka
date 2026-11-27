/**
 * Icon of a server or group (SDD §14.4): the closed library (~60 lucide icons, named in i18n)
 * in a grid with search, plus "default". A radio group: arrows move, Enter/Space pick.
 */
import { Search, type LucideIcon } from 'lucide-react';
import { useMemo, useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { ICON_CATEGORIES, searchIcons } from '@/design-system/iconLibrary';
import type { IdentityTones } from '@/design-system/identity';
import { INPUT_CLASS } from '@/design-system/primitives';

const COLUMNS = 11;

export function IconPicker({
  value,
  onChange,
  tones,
  defaultIcon: Default,
}: {
  /** Selected library key; `null` = the default icon. */
  value: string | null;
  onChange: (key: string | null) => void;
  tones: IdentityTones;
  defaultIcon: LucideIcon;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState('');
  const nameOf = (key: string) => t(`appearance.iconNames.${key}` as 'appearance.iconNames.server');
  const results = useMemo(() => searchIcons(query, nameOf), [query]); // eslint-disable-line react-hooks/exhaustive-deps -- `t` is stable per language
  const searching = query.trim().length > 0;
  const cells: { key: string | null; Icon: LucideIcon; name: string }[] = [
    ...(searching ? [] : [{ key: null, Icon: Default, name: t('appearance.icons.defaultHint') }]),
    ...(searching ? results : [...results].sort((a, b) => ICON_CATEGORIES.indexOf(a.category) - ICON_CATEGORIES.indexOf(b.category))).map((i) => ({
      key: i.key,
      Icon: i.Icon,
      name: nameOf(i.key),
    })),
  ];
  const selected = cells.findIndex((c) => c.key === value);

  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const delta = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: COLUMNS, ArrowUp: -COLUMNS }[e.key];
    if (delta === undefined || cells.length === 0) return;
    e.preventDefault();
    const from = Math.max(0, selected);
    const next = Math.min(cells.length - 1, Math.max(0, from + delta));
    onChange(cells[next]?.key ?? null);
    e.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]')[next]?.focus();
  };

  return (
    <div className="flex flex-col gap-2.5">
      <label className="relative block">
        <Search size={14} className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-fg-3" aria-hidden />
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('appearance.icons.search')}
          aria-label={t('appearance.icons.search')}
          className={cx(INPUT_CLASS, 'pl-8')}
        />
      </label>
      {cells.length === 0 ? (
        <p className="py-6 text-center text-xs text-fg-3">{t('appearance.icons.noResults', { query: query.trim() })}</p>
      ) : (
        <div
          role="radiogroup"
          aria-label={t('appearance.icon')}
          onKeyDown={onKey}
          className="grid max-h-[176px] gap-1.5 overflow-y-auto p-0.5"
          style={{ gridTemplateColumns: `repeat(${COLUMNS}, minmax(0, 1fr))` }}
        >
          {cells.map(({ key, Icon, name }, i) => {
            const on = i === selected;
            return (
              <button
                key={key ?? 'default'}
                type="button"
                role="radio"
                aria-checked={on}
                aria-label={name}
                title={name}
                tabIndex={on || (selected < 0 && i === 0) ? 0 : -1}
                onClick={() => onChange(key)}
                className={cx(
                  'grid aspect-square place-items-center rounded-md border transition-[background-color,border-color,color] duration-150',
                  !on && 'text-fg-2 hover:bg-hover hover:text-fg-1',
                  !on && (key === null ? 'border-dashed border-border-2' : 'border-transparent'),
                )}
                style={on ? { background: tones.base, borderColor: tones.base, color: tones.ink } : undefined}
              >
                <Icon size={17} strokeWidth={2} aria-hidden />
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
