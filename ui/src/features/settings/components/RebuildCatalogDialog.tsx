/**
 * "Reconstruir el registro" (RF-25): the preview of what scanning the repository
 * would change (add, mark missing, recover, without a task, unreadable), then the
 * whole change at once.
 */
import { CircleCheck, DatabaseBackup, FilePlus2, FileQuestion, FileWarning, FileX2, Lock, RefreshCw, Undo2 } from 'lucide-react';
import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Dialog, Skeleton } from '@/design-system/primitives';
import type { RebuildEntryDto, RebuildPreviewDto } from '@/lib/contracts-ops';
import { errorText } from '@/lib/errors';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useRebuildCatalog, useRebuildPreview } from '@/lib/ipc-ops';
import { useToasts } from '@/shell/toasts';
import { useOpsDialogs } from '../store/opsDialogs';

const SHOWN = 8;

export function RebuildCatalogDialog() {
  const { t } = useTranslation();
  const open = useOpsDialogs((s) => s.rebuildOpen);
  const close = useOpsDialogs((s) => s.close);
  return (
    <Dialog open={open} onOpenChange={(o) => !o && close()} size="lg" icon={<DatabaseBackup size={17} />} title={t('ops.rebuild.title')} description={t('ops.rebuild.description')}>
      {open && <RebuildBody onDone={close} />}
    </Dialog>
  );
}

function changes(p: RebuildPreviewDto): number {
  return p.toAdd.length + p.toMarkMissing.length + p.toRecover.length;
}

function RebuildBody({ onDone }: { onDone: () => void }) {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const preview = useRebuildPreview(true);
  const rebuild = useRebuildCatalog();
  const [error, setError] = useState<string | null>(null);
  const p = preview.data;

  if (preview.isError) {
    return (
      <div className="flex flex-col items-start gap-3">
        <p role="alert" className="text-sm text-err">
          {t('ops.rebuild.failed', { message: errorText(t, preview.error) })}
        </p>
        <Button icon={<RefreshCw size={14} aria-hidden />} onClick={() => void preview.refetch()}>
          {t('ops.rebuild.retry')}
        </Button>
      </div>
    );
  }
  if (!p) {
    return (
      <div className="flex flex-col gap-3" aria-busy>
        <p className="text-sm text-fg-2">{t('ops.rebuild.scanning')}</p>
        <Skeleton className="h-40 rounded-md" />
      </div>
    );
  }
  const total = changes(p);
  const lockedCount = p.unreadable.filter((u) => u.locked).length;
  return (
    <div className="flex flex-col gap-4" data-testid="rebuild-preview">
      <p className="num text-xs text-fg-2" role="status">
        {t('ops.rebuild.scanned', { count: p.scanned, unchanged: p.unchanged })}
      </p>
      {total === 0 && (
        <p className="flex items-center gap-2 rounded-md border border-border-1 bg-bg-2 px-4 py-3 text-sm text-fg-1">
          <CircleCheck size={15} className="text-ok" aria-hidden />
          {t('ops.rebuild.nothing')}
        </p>
      )}
      <Group title={t('ops.rebuild.toAdd')} icon={<FilePlus2 size={14} className="text-ok" aria-hidden />} entries={p.toAdd} />
      <Group title={t('ops.rebuild.toMarkMissing')} icon={<FileX2 size={14} className="text-warn" aria-hidden />} entries={p.toMarkMissing} />
      <Group title={t('ops.rebuild.toRecover')} icon={<Undo2 size={14} className="text-info" aria-hidden />} entries={p.toRecover} />
      <Group title={t('ops.rebuild.unassigned')} icon={<FileQuestion size={14} className="text-fg-3" aria-hidden />} entries={p.unassigned} muted />
      {p.unreadable.length > 0 && (
        <section>
          <h3 className="mb-1.5 flex items-center gap-2 text-xs font-medium text-fg-2">
            <FileWarning size={14} className="text-err" aria-hidden />
            {t('ops.rebuild.unreadable')}
            <Badge className="h-5 px-2 text-[11px]">{p.unreadable.length}</Badge>
          </h3>
          {lockedCount > 0 && (
            <p role="note" className="mb-1.5 flex items-center gap-2 text-xs text-warn">
              <Lock size={13} aria-hidden />
              {t('ops.rebuild.lockedHint', { count: lockedCount })}
            </p>
          )}
          <ul className="divide-y divide-border-1 rounded-md border border-border-1 bg-bg-2">
            {p.unreadable.slice(0, SHOWN).map((u) => (
              <li key={u.file} className="px-3 py-2">
                <p className="num truncate text-xs text-fg-1">{u.file}</p>
                <p className="text-xs text-err">{u.locked ? t('ops.rebuild.locked') : u.reason}</p>
              </li>
            ))}
          </ul>
        </section>
      )}
      {error && (
        <p role="alert" className="text-sm text-err">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2 border-t border-border-1 pt-4">
        <Button variant="ghost" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button
          variant="primary"
          icon={<DatabaseBackup size={14} aria-hidden />}
          disabled={total === 0 || rebuild.isPending}
          onClick={() => {
            setError(null);
            rebuild.mutate(undefined, {
              onSuccess: (r) => {
                toast({ tone: 'ok', text: t('ops.rebuild.done', { added: r.added, missing: r.markedMissing, recovered: r.recovered }) });
                onDone();
              },
              onError: (e) => setError(t('ops.rebuild.failed', { message: errorText(t, e) })),
            });
          }}
        >
          {rebuild.isPending ? t('ops.rebuild.applying') : t('ops.rebuild.apply')}
        </Button>
      </div>
    </div>
  );
}

function Group({ title, icon, entries, muted }: { title: string; icon: ReactNode; entries: RebuildEntryDto[]; muted?: boolean }) {
  const { t } = useTranslation();
  const locale = useLocale();
  if (entries.length === 0) return null;
  return (
    <section>
      <h3 className="mb-1.5 flex items-center gap-2 text-xs font-medium text-fg-2">
        {icon}
        {title}
        <Badge className="h-5 px-2 text-[11px]">{entries.length}</Badge>
      </h3>
      <ul className="divide-y divide-border-1 rounded-md border border-border-1 bg-bg-2">
        {entries.slice(0, SHOWN).map((e) => (
          <li key={e.file} className={muted ? 'grid grid-cols-[1fr_auto] items-center gap-3 px-3 py-2 opacity-70' : 'grid grid-cols-[1fr_auto] items-center gap-3 px-3 py-2'}>
            <div className="min-w-0">
              <p className="num truncate text-xs text-fg-1" title={e.file}>
                {e.file}
              </p>
              <p className="truncate text-xs text-fg-3">
                {[e.serverName, e.planName, e.createdAt ? formatDateTime(e.createdAt, locale) : null].filter(Boolean).join(' · ')}
              </p>
            </div>
            <span className="num text-right text-xs text-fg-3">
              {formatBytes(e.storedBytes, locale)} · {t(`ops.rebuild.source.${e.source}`)}
            </span>
          </li>
        ))}
        {entries.length > SHOWN && <li className="px-3 py-2 text-xs text-fg-3">{t('ops.rebuild.more', { count: entries.length - SHOWN })}</li>}
      </ul>
    </section>
  );
}
