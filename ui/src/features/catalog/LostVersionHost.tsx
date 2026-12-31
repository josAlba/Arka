/**
 * "No se puede reparar" (SDD §10.8), mounted once at the root: no destination keeps a sound copy
 * of this version. A full copy now (a new version from the source) or going on without it (it
 * stays in the registry as deleted and stops warning).
 */
import { CircleOff, Play } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog } from '@/design-system/primitives';
import { guardRunNow } from '@/features/daily/copyGuard';
import { errorText } from '@/lib/errors';
import { formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDeleteVersion, useRunPlanNow } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { isIncremental } from './model/rows';
import { useCatalogUi } from './store';

export function LostVersionHost() {
  const { t } = useTranslation();
  const locale = useLocale();
  const v = useCatalogUi((s) => s.lost);
  const openLost = useCatalogUi((s) => s.openLost);
  const run = useRunPlanNow();
  const drop = useDeleteVersion();
  const toast = useToasts((s) => s.push);
  const [busy, setBusy] = useState(false);
  const fail = (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });
  const close = () => openLost(null);
  if (!v) return null;

  // Nothing of it is left to keep: the new copy takes its place. A damaged file stays until the
  // user drops it (it may be all there is), and a protected version too.
  const replaces = v.status === 'missing' && !v.pinned;

  const copyNow = () => {
    close();
    void guardRunNow(v.planId, v.planName, () => {
      void run.mutateAsync(v.planId).then(() => {
        toast({ tone: 'info', text: t('ops.repair.lost.copying', { plan: v.planName }) });
        if (replaces) return drop.mutateAsync(v.id);
        return undefined;
      }).catch(fail);
    });
  };

  const goOn = () => {
    setBusy(true);
    void drop
      .mutateAsync(v.id)
      .then(() => {
        toast({ tone: 'neutral', text: t('ops.repair.lost.dropped', { file: v.file }) });
        close();
      })
      .catch(fail)
      .finally(() => setBusy(false));
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => !open && close()}
      title={t('ops.repair.lost.title')}
      icon={<CircleOff size={17} className="text-err" aria-hidden />}
      footer={
        <>
          <Button variant="ghost" onClick={close}>
            {t('common.cancel')}
          </Button>
          <Button disabled={busy || v.pinned} onClick={goOn}>
            {t('ops.repair.lost.goOn')}
          </Button>
          <Button variant="primary" icon={<Play size={14} aria-hidden />} disabled={busy} onClick={copyNow} data-autofocus>
            {t('ops.repair.lost.copyNow')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3 text-sm leading-relaxed text-fg-2">
        <p>{t(v.status === 'corrupt' ? 'ops.repair.lost.bodyCorrupt' : 'ops.repair.lost.body')}</p>
        <p className="tnum rounded-sm bg-hover px-3 py-2 text-xs text-fg-2">
          {t('catalog.confirmDelete.task', { task: `${v.serverName} · ${v.planName}`, date: formatDateTime(v.createdAt, locale) })}
        </p>
        <ul className="flex list-disc flex-col gap-1.5 pl-5">
          <li>
            {t(isIncremental(v) ? 'ops.repair.lost.copyNowHintIncremental' : 'ops.repair.lost.copyNowHint')}
            {replaces && ` ${t('ops.repair.lost.replaced')}`}
          </li>
          <li>{v.pinned ? t('ops.repair.lost.pinned') : t(v.status === 'corrupt' ? 'ops.repair.lost.goOnHintCorrupt' : 'ops.repair.lost.goOnHint')}</li>
        </ul>
      </div>
    </Dialog>
  );
}
