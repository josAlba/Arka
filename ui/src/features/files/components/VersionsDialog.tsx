/**
 * "Versiones en las copias" of a server file (SDD §14.12): the versions whose index lists it,
 * newest first, with their size, date and whether it changed; compare one with the current
 * file (diff) or restore it with the restore wizard preloaded (this file only).
 */
import { GitCompareArrows, History, RotateCcw } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Dialog } from '@/design-system/primitives';
import type { FileVersionDto } from '@/lib/contracts-files';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { getBackend } from '@/lib/ipc';
import { useFileVersions } from '@/lib/ipc-files';
import { restoreFileVersion } from '@/features/restore/entry';
import { useToasts } from '@/shell/toasts';
import { fileErrorText } from '../model/errors';
import { nameOf, relativeTo } from '../model/paths';
import { useFilesUi } from '../store';
import { DiffView } from './DiffView';

export function VersionsDialog({ serverId, path, access, onClose }: { serverId: string; path: string; access: 'sftp' | 'ftp' | 'local'; onClose(): void }) {
  const { t } = useTranslation('files');
  const { t: tt } = useTranslation();
  const locale = useLocale();
  const toast = useToasts((s) => s.push);
  const versions = useFileVersions({ serverId, path });
  const [compare, setCompare] = useState<{ version: FileVersionDto; before: string; after: string } | null>(null);
  const name = nameOf(path);
  const data = versions.data;

  const doCompare = async (v: FileVersionDto) => {
    try {
      const [old, now] = await Promise.all([getBackend().readVersionFile({ versionId: v.versionId, path }), getBackend().openTextFile({ serverId, access, path })]);
      setCompare({ version: v, before: old.kind === 'text' ? old.content : '', after: now.kind === 'text' ? now.content : '' });
    } catch (e) {
      toast({ tone: 'err', text: t('toast.failed', { message: fileErrorText(tt, t, e) }) });
    }
  };

  const restore = (v: FileVersionDto) => {
    const root = data?.plans.find((p) => p.planId === v.planId)?.root ?? '/';
    onClose();
    // The wizard is a screen of the app: the explorer steps aside.
    useFilesUi.getState().close();
    restoreFileVersion({ id: v.versionId, serverId, createdAt: v.createdAt }, relativeTo(path, root) ?? name);
  };

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()} size={compare ? 'xl' : 'lg'} icon={<History size={18} />} title={compare ? t('diff.titleVersion', { name, date: formatDateTime(compare.version.createdAt, locale) }) : t('versions.title', { name })}>
      {compare ? (
        <div className="flex flex-col gap-3">
          <DiffView before={compare.before} after={compare.after} beforeLabel={t('diff.leftVersion')} afterLabel={t('diff.rightVersion')} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setCompare(null)}>
              {t('diff.close')}
            </Button>
            <Button variant="primary" icon={<RotateCcw size={14} />} onClick={() => restore(compare.version)}>
              {t('versions.restore')}
            </Button>
          </div>
        </div>
      ) : !data ? (
        <p className="py-6 text-center text-sm text-fg-3">{t('versions.loading')}</p>
      ) : data.plans.length === 0 ? (
        <p className="py-6 text-center text-sm text-fg-3">{t('versions.notCovered')}</p>
      ) : (
        <div className="flex flex-col gap-3" data-testid="file-versions">
          {data.versions.length === 0 && <p className="py-4 text-center text-sm text-fg-3">{t('versions.none')}</p>}
          <ol className="flex flex-col gap-1.5">
            {data.versions.map((v) => (
              <li key={v.versionId} className="flex items-center gap-3 rounded-sm border border-border-1 px-3 py-2">
                <div className="min-w-0 flex-1">
                  <p className="num text-sm">{formatDateTime(v.createdAt, locale)}</p>
                  <p className="num truncate text-xs text-fg-3">
                    {formatBytes(v.size, locale)} · {t('versions.task', { task: v.planName })}
                    {v.sha256 ? ` · ${v.sha256.slice(0, 10)}…` : ''}
                  </p>
                </div>
                <Badge tone={v.changed ? 'info' : 'neutral'}>{v.changed ? t('versions.changed') : t('versions.unchanged')}</Badge>
                <Button size="sm" variant="ghost" icon={<GitCompareArrows size={13} />} onClick={() => void doCompare(v)}>
                  {t('versions.compare')}
                </Button>
                <Button size="sm" variant="secondary" icon={<RotateCcw size={13} />} onClick={() => restore(v)}>
                  {t('versions.restore')}
                </Button>
              </li>
            ))}
          </ol>
          {data.withoutIndex > 0 && <p className="text-xs text-fg-3">{t('versions.withoutIndex', { count: data.withoutIndex })}</p>}
        </div>
      )}
    </Dialog>
  );
}
