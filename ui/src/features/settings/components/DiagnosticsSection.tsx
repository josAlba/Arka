/** Diagnostics: version, paths (copyable) and the health of the moving parts. */
import { Check, CircleCheck, CircleX, ClipboardCopy, Copy, DatabaseBackup } from 'lucide-react';
import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, IconButton, Skeleton } from '@/design-system/primitives';
import { formatDuration, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDiagnostics } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { diagnosticsText } from '../model/settings';
import { useOpsDialogs } from '../store/opsDialogs';
import { Row, Section } from './Section';

export function DiagnosticsSection() {
  const { t } = useTranslation();
  const locale = useLocale();
  const toast = useToasts((s) => s.push);
  const { data: d } = useDiagnostics();
  const openRebuild = useOpsDialogs((s) => s.openRebuild);
  if (!d) {
    return (
      <Section id="diagnostics" title={t('settings.sections.diagnostics')}>
        <div className="p-5">
          <Skeleton className="h-40" />
        </div>
      </Section>
    );
  }
  const info: [string, string][] = [
    [t('settings.diagnostics.version'), d.appVersion],
    [t('settings.diagnostics.build'), d.build],
    [t('settings.diagnostics.os'), d.os],
    [t('settings.diagnostics.uptime'), formatDuration(d.uptimeS * 1000, locale)],
  ];
  const paths: [string, string][] = [
    [t('settings.diagnostics.dataDir'), d.dataDir],
    [t('settings.diagnostics.database'), d.databasePath],
    [t('settings.diagnostics.logs'), d.logsDir],
  ];
  const status: [string, boolean, string][] = [
    [t('settings.diagnostics.scheduler'), d.schedulerRunning, d.schedulerRunning ? t('settings.diagnostics.running') : t('settings.diagnostics.stopped')],
    [t('settings.diagnostics.repository'), d.repositoryMounted, d.repositoryMounted ? t('settings.diagnostics.mounted') : t('settings.diagnostics.notMounted')],
    [t('settings.diagnostics.keychain'), d.keychainAvailable, d.keychainAvailable ? t('settings.diagnostics.available') : t('settings.diagnostics.unavailable')],
    [t('settings.diagnostics.outbox'), d.pendingOutbox < 100, formatNumber(d.pendingOutbox, locale)],
    [t('settings.diagnostics.activeRuns'), true, formatNumber(d.activeRuns, locale)],
  ];
  const copyAll = () => {
    const text = diagnosticsText([...info, ...paths, ...status.map(([k, , v]): [string, string] => [k, v])]);
    void navigator.clipboard?.writeText(text).then(() => toast({ tone: 'ok', text: t('settings.diagnostics.copied') }));
  };
  return (
    <Section id="diagnostics" title={t('settings.sections.diagnostics')}>
      <div className="grid grid-cols-4 gap-4 px-5 py-4">
        {info.map(([k, v]) => (
          <div key={k} className="min-w-0">
            <p className="text-xs text-fg-3">{k}</p>
            <p className="num mt-1 truncate text-sm text-fg-1" title={v}>
              {v}
            </p>
          </div>
        ))}
      </div>
      <Row label={t('settings.diagnostics.paths')} stacked>
        <ul className="flex flex-col gap-1">
          {paths.map(([k, v]) => (
            <PathRow key={k} label={k} value={v} />
          ))}
        </ul>
      </Row>
      <Row label={t('settings.diagnostics.status')} stacked>
        <ul className="grid grid-cols-2 gap-x-6 gap-y-2">
          {status.map(([k, ok, v]) => (
            <Status key={k} label={k} ok={ok} value={v} />
          ))}
        </ul>
      </Row>
      <Row
        label={t('ops.rebuild.row')}
        hint={t('ops.rebuild.rowHint')}
        control={
          <Button icon={<DatabaseBackup size={14} aria-hidden />} onClick={openRebuild}>
            {t('ops.rebuild.open')}
          </Button>
        }
      />
      <div className="flex justify-end px-5 py-3">
        <Button icon={<ClipboardCopy size={14} aria-hidden />} onClick={copyAll}>
          {t('settings.diagnostics.copy')}
        </Button>
      </div>
    </Section>
  );
}

function PathRow({ label, value }: { label: string; value: string }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  return (
    <li className="grid grid-cols-[140px_1fr_auto] items-center gap-3">
      <span className="text-xs text-fg-3">{label}</span>
      <span className="num truncate text-[13px] text-fg-1" title={value}>
        {value}
      </span>
      <IconButton
        size="sm"
        label={copied ? t('common.copied') : `${t('settings.diagnostics.copyPath')}: ${label}`}
        icon={copied ? <Check size={13} className="text-ok" /> : <Copy size={13} />}
        onClick={() =>
          void navigator.clipboard?.writeText(value).then(() => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1_500);
          })
        }
      />
    </li>
  );
}

function Status({ label, ok, value }: { label: string; ok: boolean; value: ReactNode }) {
  return (
    <li className="flex items-center gap-2 text-sm">
      {ok ? <CircleCheck size={14} className="text-ok" aria-hidden /> : <CircleX size={14} className="text-err" aria-hidden />}
      <span className="text-fg-2">{label}</span>
      <span className="num ml-auto text-fg-1">{value}</span>
    </li>
  );
}
