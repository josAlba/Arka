/**
 * "Ver logs" (RF-32, SDD §14.8): the last lines of a container and, with "Seguir", the new
 * ones live. The stream is opened while the dialog is open and closed with it; the lines
 * live only in memory (nothing is stored nor logged).
 */
import { CircleAlert, CircleCheck, Copy, Radio, ScrollText, Search } from 'lucide-react';
import { useDeferredValue, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog, Segmented, Switch, TextInput } from '@/design-system/primitives';
import type { ContainerDto } from '@/lib/contracts-containers';
import { useContainerLogs, type LogsStatus } from '@/lib/ipc-containers';
import { filterLines, linesText } from '@/lib/log-ring';
import { useLocale } from '@/lib/hooks';
import { useToasts } from '@/shell/toasts';
import { useContainerErrorText } from '../../hooks/useContainerErrorText';
import { LogLines } from './LogLines';

const TAILS = ['100', '500', '1000', '5000'] as const;
type Tail = (typeof TAILS)[number];

function StatusIcon({ status }: { status: LogsStatus }) {
  if (status === 'error') return <CircleAlert size={13} className="text-err" aria-hidden />;
  if (status === 'streaming') return <Radio size={13} className="text-ok" aria-hidden />;
  return <CircleCheck size={13} className="text-fg-3" aria-hidden />;
}

export function LogsDialog({ container, serverName, onClose }: { container: ContainerDto; serverName: string; onClose(): void }) {
  const { t } = useTranslation('containers');
  const locale = useLocale();
  const errorText = useContainerErrorText();
  const toast = useToasts((s) => s.push);
  const [tail, setTail] = useState<Tail>('500');
  const [follow, setFollow] = useState(true);
  const [timestamps, setTimestamps] = useState(false);
  const [search, setSearch] = useState('');
  const query = useDeferredValue(search);
  const logs = useContainerLogs(container.serverId, container.id, { tail: Number(tail), follow, timestamps });
  const shown = useMemo(() => filterLines(logs.lines, query), [logs.lines, query]);
  const count = new Intl.NumberFormat(locale).format(logs.lines.length);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(linesText(shown, timestamps));
      toast({ tone: 'ok', text: t('logs.copied', { count: shown.length }) });
    } catch {
      toast({ tone: 'err', text: t('logs.copyFailed') });
    }
  };

  const statusText =
    logs.status === 'error'
      ? t('logs.failed', { reason: logs.error !== undefined ? errorText(logs.error) : (logs.message ?? '') })
      : logs.message
        ? t('logs.ended', { reason: logs.message })
        : t(`logs.status.${logs.status}`);

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      size="sheet"
      icon={<ScrollText size={17} aria-hidden />}
      title={t('logs.title', { name: container.name })}
      description={t('logs.subtitle', { server: serverName, image: container.image })}
    >
      <div className="flex h-full min-h-0 flex-col gap-3" data-testid="container-logs">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <div className="flex items-center gap-2">
            <span className="text-xs text-fg-3">{t('logs.tail')}</span>
            <Segmented
              size="sm"
              label={t('logs.tail')}
              value={tail}
              onChange={setTail}
              options={TAILS.map((v) => ({ value: v, label: new Intl.NumberFormat(locale).format(Number(v)) }))}
            />
          </div>
          <label className="flex items-center gap-2 text-sm text-fg-2">
            <Switch checked={follow} onCheckedChange={setFollow} label={t('logs.follow')} />
            {t('logs.follow')}
          </label>
          <label className="flex items-center gap-2 text-sm text-fg-2">
            <Switch checked={timestamps} onCheckedChange={setTimestamps} label={t('logs.timestamps')} />
            {t('logs.timestamps')}
          </label>
          <TextInput
            className="ml-auto w-64"
            leading={<Search size={13} />}
            type="search"
            aria-label={t('logs.search')}
            placeholder={t('logs.search')}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
          <Button size="md" icon={<Copy size={13} />} disabled={shown.length === 0} onClick={() => void copy()}>
            {t('logs.copy')}
          </Button>
        </div>
        <LogLines
          lines={shown}
          showTimestamps={timestamps}
          emptyText={logs.lines.length > 0 && query.trim() ? t('logs.noMatches', { search: query.trim() }) : logs.status === 'opening' ? t('logs.status.opening') : t('logs.empty')}
        />
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-fg-3">
          <span className="flex items-center gap-1.5" role="status" data-testid="container-logs-status" data-status={logs.status}>
            <StatusIcon status={logs.status} />
            <span className={logs.status === 'error' ? 'text-err' : 'text-fg-2'}>{statusText}</span>
            <span className="num">
              · {query.trim() ? t('logs.matching', { shown: new Intl.NumberFormat(locale).format(shown.length), total: count }) : t('logs.lines', { count: logs.lines.length })}
            </span>
          </span>
          <span>{t('logs.notStored')}</span>
        </div>
      </div>
    </Dialog>
  );
}
