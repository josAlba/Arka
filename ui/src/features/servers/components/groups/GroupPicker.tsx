/** Group of a server in its editor: "Sin grupo" + one pill per group (a radio group). */
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { useTheme } from '@/design-system/useTheme';
import type { ServerGroupDto } from '@/lib/contracts';
import { GroupDot } from './GroupDot';
import { chipColors } from './chipColors';

export function GroupPicker({
  groups,
  value,
  onChange,
  labelledBy,
}: {
  groups: readonly ServerGroupDto[];
  value: string | null;
  onChange: (groupId: string | null) => void;
  labelledBy: string;
}) {
  const { t } = useTranslation();
  const { theme } = useTheme();
  const options = [{ id: null, name: t('groups.editor.none'), identity: null }, ...groups.map((g) => ({ id: g.id, name: g.name, identity: g.identity }))];
  return (
    <div role="radiogroup" aria-labelledby={labelledBy} className="flex flex-wrap gap-1.5">
      {options.map((o) => {
        const selected = o.id === value;
        return (
          <button
            key={o.id ?? 'none'}
            type="button"
            role="radio"
            aria-checked={selected}
            onClick={() => onChange(o.id)}
            className={cx(
              'flex h-7 items-center gap-1.5 rounded-full border px-3 text-xs font-medium transition-[background-color,border-color,color] duration-150',
              selected ? 'text-fg-1' : 'border-border-2 text-fg-2 hover:bg-hover hover:text-fg-1',
            )}
            style={selected ? chipColors(o.identity, theme) : undefined}
          >
            <GroupDot identity={o.identity} size={16} icon />
            {o.name}
          </button>
        );
      })}
    </div>
  );
}
