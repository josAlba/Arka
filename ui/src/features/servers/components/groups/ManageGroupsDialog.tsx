/**
 * Group management (SDD §14.4 "Servidores"): create, rename, colour, reorder (drag or
 * Alt+↑/↓ on the handle) and delete. Changes apply at once; "Hecho" only closes.
 */
import { ArrowDown, ArrowUp, FolderTree, GripVertical, Plus, Trash2 } from 'lucide-react';
import { Reorder, useDragControls } from 'motion/react';
import { useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { identityTones, nextIdentityColor } from '@/design-system/identity';
import { useTheme } from '@/design-system/useTheme';
import { Button, Dialog, IconButton, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { errorCode, errorText } from '@/lib/errors';
import type { ServerGroupDto } from '@/lib/contracts';
import { useCreateServerGroup, useRenameServerGroup, useReorderServerGroups, useServerGroups } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { useGroupDialogs } from '../../groupDialogs';
import { GroupDot } from './GroupDot';
import { GROUP_NAME_MAX } from './EditGroupDialog';

export function ManageGroupsDialog({ open, onClose, createFirst }: { open: boolean; onClose: () => void; createFirst?: boolean }) {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const groups = useServerGroups();
  const create = useCreateServerGroup();
  const reorder = useReorderServerGroups();
  const [order, setOrder] = useState<ServerGroupDto[]>([]);
  const [draft, setDraft] = useState('');
  const [error, setError] = useState<string | null>(null);

  // Follow the server, except while the user drags.
  const [dragging, setDragging] = useState(false);
  const [synced, setSynced] = useState<ServerGroupDto[] | undefined>(undefined);
  if (!dragging && groups.data && groups.data !== synced) {
    setSynced(groups.data);
    setOrder(groups.data);
  }

  const commitOrder = (next: ServerGroupDto[]) => {
    const ids = next.map((g) => g.id);
    if (ids.join() === (groups.data ?? []).map((g) => g.id).join()) return;
    reorder.mutate(ids, { onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }) });
  };

  const move = (index: number, step: number) => {
    const target = index + step;
    if (target < 0 || target >= order.length) return;
    const next = [...order];
    const [item] = next.splice(index, 1);
    if (!item) return;
    next.splice(target, 0, item);
    setOrder(next);
    commitOrder(next);
  };

  const add = () => {
    const name = draft.trim();
    if (!name || name.length > GROUP_NAME_MAX) return;
    create.mutate(
      { name, color: nextIdentityColor(order) },
      {
        onSuccess: () => {
          setDraft('');
          setError(null);
          toast({ tone: 'ok', text: t('groups.toast.created', { name }) });
        },
        onError: (e) => setError(errorCode(e) === 'name_taken' ? t('toast.errors.name_taken') : errorText(t, e)),
      },
    );
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={t('groups.manage.title')}
      description={t('groups.manage.description')}
      icon={<FolderTree size={17} />}
      size="lg"
      footer={
        <Button variant="primary" onClick={onClose}>
          {t('groups.manage.done')}
        </Button>
      }
    >
      {order.length === 0 ? (
        <p className="rounded-md border border-dashed border-border-2 px-4 py-6 text-center text-sm text-fg-3">{t('groups.manage.empty')}</p>
      ) : (
        <Reorder.Group axis="y" values={order} onReorder={setOrder} className="flex flex-col gap-2" aria-label={t('groups.manage.title')}>
          {order.map((g, i) => (
            <GroupRow
              key={g.id}
              group={g}
              first={i === 0}
              last={i === order.length - 1}
              onMove={(step) => move(i, step)}
              onDragStart={() => setDragging(true)}
              onDragEnd={() => {
                setDragging(false);
                commitOrder(order);
              }}
            />
          ))}
        </Reorder.Group>
      )}

      <form
        className="mt-4 flex items-start gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          add();
        }}
      >
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <TextInput
            aria-label={t('groups.manage.newPlaceholder')}
            placeholder={t('groups.manage.newPlaceholder')}
            value={draft}
            autoFocus={createFirst}
            data-autofocus={createFirst ? true : undefined}
            aria-invalid={error ? true : undefined}
            onChange={(e) => {
              setDraft(e.target.value);
              setError(null);
            }}
          />
          {(error || draft.trim().length > GROUP_NAME_MAX) && (
            <p className="text-xs text-err" role="alert">
              {error ?? t('groups.manage.tooLong')}
            </p>
          )}
        </div>
        <Button type="submit" icon={<Plus size={14} aria-hidden />} disabled={!draft.trim() || create.isPending}>
          {t('groups.manage.add')}
        </Button>
      </form>
    </Dialog>
  );
}

function GroupRow({
  group: g,
  first,
  last,
  onMove,
  onDragStart,
  onDragEnd,
}: {
  group: ServerGroupDto;
  first: boolean;
  last: boolean;
  onMove: (step: number) => void;
  onDragStart: () => void;
  onDragEnd: () => void;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const toast = useToasts((s) => s.push);
  const rename = useRenameServerGroup();
  const { theme } = useTheme();
  const openDialog = useGroupDialogs((s) => s.open);
  const controls = useDragControls();
  const [name, setName] = useState(g.name);
  const [storedName, setStoredName] = useState(g.name);
  if (g.name !== storedName) {
    setStoredName(g.name);
    setName(g.name);
  }

  const commitName = () => {
    const trimmed = name.trim();
    if (trimmed === g.name) return;
    if (!trimmed || trimmed.length > GROUP_NAME_MAX) {
      setName(g.name);
      return;
    }
    rename.mutate(
      { groupId: g.id, name: trimmed },
      {
        onError: (e) => {
          setName(g.name);
          toast({ tone: 'err', text: errorCode(e) === 'name_taken' ? t('toast.errors.name_taken') : t('toast.commandFailed', { message: errorText(t, e) }) });
        },
      },
    );
  };

  const onHandleKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key === 'ArrowUp' && !first) {
      e.preventDefault();
      onMove(-1);
    } else if (e.key === 'ArrowDown' && !last) {
      e.preventDefault();
      onMove(1);
    }
  };

  return (
    <Reorder.Item
      value={g}
      dragListener={false}
      dragControls={controls}
      onDragStart={onDragStart}
      onDragEnd={onDragEnd}
      transition={reduced ? reducedPreset : spring.snappy}
      whileDrag={reduced ? undefined : { scale: 1.01, boxShadow: 'var(--shadow-float)' }}
      className="relative flex items-center gap-3 rounded-md border border-border-1 bg-bg-2 py-2 pr-2 pl-1.5"
      style={{ borderLeft: `3px solid ${identityTones(g.identity.hue, theme).base}` }}
    >
      <button
        type="button"
        aria-label={`${t('groups.manage.reorder')}: ${g.name}`}
        title={t('groups.manage.reorder')}
        onPointerDown={(e) => controls.start(e)}
        onKeyDown={onHandleKey}
        className="grid h-8 w-6 shrink-0 cursor-grab touch-none place-items-center rounded-sm text-fg-3 hover:bg-hover hover:text-fg-1 active:cursor-grabbing"
      >
        <GripVertical size={15} aria-hidden />
      </button>
      <button
        type="button"
        aria-label={t('appearance.editOf', { name: g.name })}
        title={t('appearance.editOf', { name: g.name })}
        onClick={() => openDialog({ kind: 'edit', groupId: g.id, focus: 'color' })}
        className="group/appearance relative grid shrink-0 place-items-center rounded-full outline-offset-2 transition-transform duration-150 hover:scale-105"
      >
        <GroupDot identity={g.identity} size={30} icon />
      </button>
      <div className="w-44 shrink-0">
        <TextInput
          aria-label={t('groups.manage.nameLabel', { name: g.name })}
          value={name}
          onChange={(e) => setName(e.target.value)}
          onBlur={commitName}
          onKeyDown={(e) => {
            if (e.key === 'Enter') e.currentTarget.blur();
            if (e.key === 'Escape') setName(g.name);
          }}
          className="font-medium"
        />
      </div>
      <Button size="sm" variant="ghost" className="shrink-0" onClick={() => openDialog({ kind: 'edit', groupId: g.id, focus: 'color' })}>
        {t('appearance.customize')}
      </Button>
      <span className="ml-auto shrink-0 text-xs whitespace-nowrap text-fg-3">
        {t('groups.servers', { count: g.serverCount })} · {t('groups.tasks', { count: g.planCount })}
      </span>
      <div className="flex shrink-0 items-center">
        <IconButton size="sm" label={t('groups.manage.moveUp', { name: g.name })} icon={<ArrowUp size={13} />} disabled={first} onClick={() => onMove(-1)} />
        <IconButton size="sm" label={t('groups.manage.moveDown', { name: g.name })} icon={<ArrowDown size={13} />} disabled={last} onClick={() => onMove(1)} />
        <IconButton
          size="sm"
          label={t('groups.manage.deleteOf', { name: g.name })}
          icon={<Trash2 size={13} />}
          className="hover:text-err"
          onClick={() => openDialog({ kind: 'delete', groupId: g.id })}
        />
      </div>
    </Reorder.Item>
  );
}
