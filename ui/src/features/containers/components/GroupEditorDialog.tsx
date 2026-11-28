/**
 * The editor of a container group (SDD §6.9, §14.8): name, colour and icon, and its
 * rules — the exact ones (what dragging created) and the patterns written by hand (name
 * and/or image, every server or one) — with a live preview of who enters, who leaves and
 * who an earlier group keeps (`PreviewGroupMembership`).
 */
import { Boxes, Plus, Trash2 } from 'lucide-react';
import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { identityTones, nextIdentityColor, hueOf } from '@/design-system/identity';
import { Button, Dialog, Field, IconButton, TextInput } from '@/design-system/primitives';
import { useTheme } from '@/design-system/useTheme';
import { ColorField } from '@/features/servers/components/appearance/ColorField';
import { IconPicker } from '@/features/servers/components/appearance/IconPicker';
import type { IconRef, IdentityColor } from '@/lib/contracts';
import type { ContainerGroupDto, ContainerMapDto, ContainerRefDto, SelectorDto } from '@/lib/contracts-containers';
import { errorCode, errorText } from '@/lib/errors';
import {
  useChangeContainerGroupAppearance,
  useCreateContainerGroup,
  useMembershipPreview,
  useMoveContainerToGroup,
  useRenameContainerGroup,
  useSetContainerGroupSelectors,
} from '@/lib/ipc-containers';
import { useToasts } from '@/shell/toasts';
import { useContainersUi, type Selected } from '../store';

export const GROUP_NAME_MAX = 48;

type PatternDraft = { serverId: string; name: string; image: string };

function isPattern(s: SelectorDto): s is Extract<SelectorDto, { kind: 'pattern' }> {
  return s.kind === 'pattern';
}

function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const id = setTimeout(() => setV(value), ms);
    return () => clearTimeout(id);
  }, [value, ms]);
  return v;
}

function ruleText(t: TFunction<'containers'>, s: SelectorDto, serverName: (id: string) => string): string {
  switch (s.kind) {
    case 'container':
      return t('editor.rule.container', { name: s.name, server: serverName(s.serverId) });
    case 'composeService':
      return t('editor.rule.composeService', { service: s.service, project: s.project, server: serverName(s.serverId) });
    case 'composeProject':
      return t('editor.rule.composeProject', { project: s.project, server: serverName(s.serverId) });
    case 'pattern':
      return [s.name ? t('editor.rule.name', { glob: s.name }) : null, s.image ? t('editor.rule.image', { glob: s.image }) : null, s.serverId ? serverName(s.serverId) : null]
        .filter(Boolean)
        .join(' · ');
  }
}

function RefList({ title, items, tone, groupName }: { title: string; items: ContainerRefDto[]; tone: string; groupName: (id?: string) => string | null }) {
  const { t } = useTranslation('containers');
  if (items.length === 0) return null;
  return (
    <div className="flex flex-col gap-1">
      <h4 className={`text-xs font-semibold ${tone}`}>
        {title} · <span className="num">{items.length}</span>
      </h4>
      <ul className="flex flex-col gap-0.5">
        {items.slice(0, 8).map((c) => (
          <li key={`${c.serverId}/${c.name}`} className="flex items-center gap-2 text-xs">
            <span className="truncate font-medium text-fg-1">{c.name}</span>
            <span className="truncate text-fg-3">{c.serverName}</span>
            {groupName(c.groupId) && <span className="ml-auto shrink-0 text-fg-3">{t('editor.fromGroup', { group: groupName(c.groupId) })}</span>}
          </li>
        ))}
        {items.length > 8 && <li className="text-xs text-fg-3">+{items.length - 8}</li>}
      </ul>
    </div>
  );
}

export function GroupEditorDialog({ map, group, open, onClose, initialMembers = [] }: { map: ContainerMapDto; group: ContainerGroupDto | null; open: boolean; onClose: () => void; initialMembers?: Selected[] }) {
  const { t } = useTranslation('containers');
  const { t: tg } = useTranslation();
  const { theme } = useTheme();
  const toast = useToasts((s) => s.push);
  const create = useCreateContainerGroup();
  const rename = useRenameContainerGroup();
  const appearance = useChangeContainerGroupAppearance();
  const setSelectors = useSetContainerGroupSelectors();
  const move = useMoveContainerToGroup();
  const clearPicked = useContainersUi((s) => s.clearPicked);
  const [name, setName] = useState(group?.name ?? '');
  const [color, setColor] = useState<IdentityColor>(group?.color ?? nextIdentityColor(map.groups.map((g) => ({ identity: { color: g.color } }))));
  const [icon, setIcon] = useState<string | null>(group?.icon?.kind === 'library' ? group.icon.key : null);
  const [exact, setExact] = useState<SelectorDto[]>(group?.selectors.filter((s) => !isPattern(s)) ?? []);
  const [patterns, setPatterns] = useState<PatternDraft[]>(
    (group?.selectors.filter(isPattern) ?? []).map((p) => ({ serverId: p.serverId ?? '', name: p.name ?? '', image: p.image ?? '' })),
  );
  const [error, setError] = useState<string | null>(null);
  const tones = useMemo(() => identityTones(color, theme), [color, theme]);
  const serverName = (id: string) => map.servers.find((s) => s.id === id)?.name ?? id;
  const groupName = (id?: string) => (id ? (map.groups.find((g) => g.id === id)?.name ?? null) : null);

  const selectors = useMemo<SelectorDto[]>(
    () => [
      ...exact,
      ...patterns
        .filter((p) => p.name.trim() || p.image.trim())
        .map((p) => ({
          kind: 'pattern' as const,
          ...(p.serverId ? { serverId: p.serverId } : {}),
          ...(p.name.trim() ? { name: p.name.trim() } : {}),
          ...(p.image.trim() ? { image: p.image.trim() } : {}),
        })),
    ],
    [exact, patterns],
  );
  const debounced = useDebounced(selectors, 250);
  const preview = useMembershipPreview(group?.id ?? null, open ? debounced : null);
  const unmatched = new Set(preview.data?.unmatchedSelectors ?? []);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError(t('editor.nameRequired'));
      return;
    }
    const iconRef: IconRef | undefined = icon ? { kind: 'library', key: icon } : undefined;
    try {
      if (group) {
        if (trimmed !== group.name) await rename.mutateAsync({ groupId: group.id, name: trimmed });
        if (hueOf(color) !== group.hue || icon !== (group.icon?.kind === 'library' ? group.icon.key : null)) {
          await appearance.mutateAsync({ groupId: group.id, color, ...(iconRef ? { icon: iconRef } : {}) });
        }
        if (JSON.stringify(selectors) !== JSON.stringify(group.selectors)) await setSelectors.mutateAsync({ groupId: group.id, selectors });
      } else {
        const id = await create.mutateAsync({ name: trimmed, color, ...(iconRef ? { icon: iconRef } : {}) });
        if (selectors.length > 0) await setSelectors.mutateAsync({ groupId: id, selectors });
        // "Nuevo grupo con la selección": each picked container moves in (one exact rule).
        for (const m of initialMembers) {
          const c = map.containers.find((x) => x.id === m.containerId);
          if (c) await move.mutateAsync({ target: { kind: 'container', serverId: c.serverId, name: c.name }, groupId: id });
        }
        clearPicked();
      }
      onClose();
    } catch (err) {
      if (errorCode(err) === 'name_taken') setError(t('editor.nameTaken'));
      else toast({ tone: 'err', text: t('toast.failed', { message: errorText(tg, err) }) });
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={group ? t('editor.titleEdit', { name: group.name }) : t('editor.titleNew')}
      icon={<Boxes size={16} />}
      size="xl"
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t('editor.cancel')}
          </Button>
          <Button variant="primary" type="submit" form="container-group-editor" disabled={create.isPending || setSelectors.isPending}>
            {group ? t('editor.save') : t('editor.create')}
          </Button>
        </>
      }
    >
      <form id="container-group-editor" onSubmit={(e) => void submit(e)} className="grid grid-cols-[minmax(0,1fr)_300px] gap-6" data-testid="container-group-editor">
        <div className="flex min-w-0 flex-col gap-4">
          <Field label={t('editor.name')} error={error}>
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                aria-describedby={describedBy}
                aria-invalid={invalid}
                value={name}
                maxLength={GROUP_NAME_MAX}
                autoFocus
                onChange={(e) => {
                  setName(e.target.value);
                  setError(null);
                }}
              />
            )}
          </Field>
          <div className="flex flex-col gap-2">
            <h3 className="text-xs font-medium text-fg-2">{t('editor.rules')}</h3>
            <p className="text-xs leading-relaxed text-fg-3">{t('editor.rulesHint')}</p>
            <ul className="flex flex-col gap-1.5">
              {exact.map((s, i) => (
                <li key={JSON.stringify(s)} className="flex items-center gap-2 rounded-sm border border-border-1 bg-bg-2 px-3 py-1.5 text-sm">
                  <span className="min-w-0 flex-1 truncate text-fg-1">{ruleText(t, s, serverName)}</span>
                  {unmatched.has(i) && <span className="shrink-0 text-xs text-fg-3">{t('editor.noMatches')}</span>}
                  <IconButton size="sm" variant="ghost" label={t('editor.removeRule')} icon={<Trash2 size={13} />} onClick={() => setExact(exact.filter((_, j) => j !== i))} />
                </li>
              ))}
              {patterns.map((p, i) => (
                <li key={`pattern-${i}`} className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_150px_auto] items-end gap-2 rounded-sm border border-border-1 bg-bg-2 px-3 py-2">
                  <Field label={t('editor.patternName')}>
                    {({ id }) => <TextInput id={id} mono value={p.name} placeholder="db-*" onChange={(e) => setPatterns(patterns.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)))} />}
                  </Field>
                  <Field label={t('editor.patternImage')}>
                    {({ id }) => <TextInput id={id} mono value={p.image} placeholder="*postgres*" onChange={(e) => setPatterns(patterns.map((x, j) => (j === i ? { ...x, image: e.target.value } : x)))} />}
                  </Field>
                  <Field label={t('editor.patternServer')}>
                    {({ id }) => (
                      <select
                        id={id}
                        className="h-8 rounded-sm border border-border-2 bg-bg-1 px-2 text-sm text-fg-1"
                        value={p.serverId}
                        onChange={(e) => setPatterns(patterns.map((x, j) => (j === i ? { ...x, serverId: e.target.value } : x)))}
                      >
                        <option value="">{t('editor.anyServer')}</option>
                        {map.servers.map((s) => (
                          <option key={s.id} value={s.id}>
                            {s.name}
                          </option>
                        ))}
                      </select>
                    )}
                  </Field>
                  <div className="flex items-center gap-1 pb-0.5">
                    {unmatched.has(exact.length + i) && <span className="text-xs text-fg-3">{t('editor.noMatches')}</span>}
                    <IconButton size="sm" variant="ghost" label={t('editor.removeRule')} icon={<Trash2 size={13} />} onClick={() => setPatterns(patterns.filter((_, j) => j !== i))} />
                  </div>
                </li>
              ))}
            </ul>
            <Button size="sm" variant="secondary" icon={<Plus size={13} />} className="self-start" onClick={() => setPatterns([...patterns, { serverId: '', name: '', image: '' }])}>
              {t('editor.addPattern')}
            </Button>
          </div>
          <div className="flex flex-col gap-3 rounded-md border border-border-1 bg-bg-0/40 px-4 py-3" aria-live="polite" data-testid="membership-preview">
            <h3 className="text-xs font-semibold tracking-wide text-fg-2 uppercase">{t('editor.preview')}</h3>
            <p className="text-sm text-fg-1">{t('editor.members', { count: (preview.data?.members.length ?? 0) + initialMembers.length })}</p>
            {preview.data && (
              <div className="grid grid-cols-3 gap-4">
                <RefList title={t('editor.entering')} items={preview.data.entering} tone="text-ok" groupName={groupName} />
                <RefList title={t('editor.leaving')} items={preview.data.leaving} tone="text-warn" groupName={groupName} />
                <RefList title={t('editor.shadowed')} items={preview.data.shadowed} tone="text-fg-2" groupName={groupName} />
              </div>
            )}
          </div>
        </div>
        <div className="flex flex-col gap-4">
          <div className="flex flex-col gap-2">
            <h3 className="text-xs font-medium text-fg-2">{t('editor.color')}</h3>
            <ColorField value={color} onChange={(c) => c && setColor(c)} inherited={{ hue: hueOf(color), label: name || t('editor.titleNew') }} />
          </div>
          <div className="flex flex-col gap-2">
            <h3 className="text-xs font-medium text-fg-2">{t('editor.icon')}</h3>
            <IconPicker value={icon} onChange={setIcon} tones={tones} defaultIcon={Boxes} />
          </div>
        </div>
      </form>
    </Dialog>
  );
}
