/**
 * Report of a version (SDD §12.3): a wide sheet with Resumen · Tablas · Ficheros · Avisos · Log
 * and "Exportar HTML". Versions from before the index show the summary and a friendly note.
 */
import { Download, FileText, ScrollText, TriangleAlert } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Button, Dialog, Skeleton, Tabs } from '@/design-system/primitives';
import { TONE_TINT } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { VersionReportDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useExportVersionReport, useVersionReport } from '@/lib/ipc';
import { LoadError } from '@/shell/LoadError';
import { useToasts } from '@/shell/toasts';
import { downloadText } from '../../hooks/useDownload';
import { useCatalogUi, type ReportTab } from '../../store';
import { ExploreButton } from '@/features/data-explorer/components/ExploreButton';
import { exploreBlock } from '@/features/data-explorer/entry';
import { RunLog } from '../RunDetail';
import { EmptyNote } from './bits';
import { ReportFiles } from './ReportFiles';
import { ReportSummary } from './ReportSummary';
import { ReportTables } from './ReportTables';

const TAB_ID = 'version-report';

export function ReportDialog() {
  const { t } = useTranslation();
  const locale = useLocale();
  const versionId = useCatalogUi((s) => s.reportVersionId);
  const openReport = useCatalogUi((s) => s.openReport);
  const q = useVersionReport(versionId);
  const report = q.data && q.data.summary.versionId === versionId ? q.data : undefined;
  const s = report?.summary;
  return (
    <Dialog
      open={versionId !== null}
      onOpenChange={(open) => !open && openReport(null)}
      size="sheet"
      icon={<FileText size={17} />}
      title={s ? t('catalog.index.report.title', { task: s.planName }) : t('catalog.index.report.loading')}
      description={s ? t('catalog.index.report.description', { server: s.serverName, date: formatDateTime(s.createdAt, locale), file: s.file }) : undefined}
    >
      {versionId &&
        (q.isError && !report ? (
          <LoadError error={q.error} onRetry={() => void q.refetch()} />
        ) : report ? (
          <ReportBody report={report} />
        ) : (
          <div className="flex flex-col gap-3 py-2" aria-busy aria-label={t('catalog.index.report.loading')}>
            <Skeleton className="h-10 w-full" />
            <Skeleton className="h-24 w-full" />
            <Skeleton className="h-56 w-full" />
          </div>
        ))}
    </Dialog>
  );
}

function ReportBody({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const tab = useCatalogUi((s) => s.reportTab);
  const setTab = useCatalogUi((s) => s.setReportTab);
  const exporter = useExportVersionReport();
  const toast = useToasts((s) => s.push);
  const warnings = report.warnings.length;
  const log = useMemo(
    () => ({ logPath: report.summary.file, log: report.log.map((l) => ({ ts: l.at, level: l.level, message: l.message })) }),
    [report.log, report.summary.file],
  );

  const onExport = () =>
    exporter.mutate(report.summary.versionId, {
      onSuccess: (out) => {
        downloadText(out.fileName, out.html);
        toast({ tone: 'ok', text: t('catalog.index.report.exported', { file: out.fileName }) });
      },
      onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
    });

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="sticky top-0 z-10 -mx-6 flex shrink-0 items-end justify-between gap-4 border-b border-border-1 bg-bg-1 px-6">
        <Tabs<ReportTab>
          value={tab}
          onChange={setTab}
          label={t('catalog.index.report.tabs.label')}
          idPrefix={TAB_ID}
          className="-mb-px -ml-3"
          items={[
            { value: 'summary', label: t('catalog.index.report.tabs.summary') },
            { value: 'tables', label: t('catalog.index.report.tabs.tables') },
            { value: 'files', label: t('catalog.index.report.tabs.files') },
            {
              value: 'warnings',
              label: t('catalog.index.report.tabs.warnings'),
              badge:
                warnings > 0 ? (
                  <span className="num rounded-full px-1.5 text-[11px] text-warn" style={{ background: TONE_TINT.warn }}>
                    {warnings}
                  </span>
                ) : undefined,
            },
            { value: 'log', label: t('catalog.index.report.tabs.log') },
          ]}
        />
        <span className="mb-2 flex items-center gap-2">
          {report.summary.kind === 'database' && (
            <ExploreButton versionId={report.summary.versionId} block={exploreBlock(report.summary)} onOpen={() => useCatalogUi.getState().openReport(null)} />
          )}
          <Button size="sm" icon={<Download size={13} aria-hidden />} disabled={exporter.isPending} onClick={onExport}>
            {t('catalog.index.report.export')}
          </Button>
        </span>
      </div>
      <AnimatePresence mode="wait" initial={false}>
        <motion.div
          key={tab}
          id={`${TAB_ID}-${tab}`}
          role="tabpanel"
          aria-labelledby={`${TAB_ID}-tab-${tab}`}
          className="flex min-h-0 flex-1 flex-col pt-5"
          initial={{ opacity: 0, y: reduced ? 0 : 4 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0 }}
          transition={reduced ? reducedPreset : smooth}
        >
          {tab === 'summary' && <ReportSummary report={report} />}
          {tab === 'tables' && (report.hasIndex ? <ReportTables report={report} /> : <NoIndex />)}
          {tab === 'files' && (report.hasIndex ? <ReportFiles report={report} /> : <NoIndex />)}
          {tab === 'warnings' && (report.hasIndex ? <Warnings report={report} /> : <NoIndex />)}
          {tab === 'log' &&
            (!report.hasIndex ? (
              <NoIndex />
            ) : report.log.length === 0 ? (
              <EmptyNote icon={<ScrollText size={16} aria-hidden />} body={t('catalog.index.log.empty')} />
            ) : (
              <RunLog run={log} />
            ))}
        </motion.div>
      </AnimatePresence>
    </div>
  );
}

function NoIndex() {
  const { t } = useTranslation();
  return <EmptyNote icon={<FileText size={16} aria-hidden />} title={t('catalog.index.report.noIndex.title')} body={t('catalog.index.report.noIndex.body')} />;
}

function Warnings({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  if (report.warnings.length === 0) return <EmptyNote icon={<TriangleAlert size={16} aria-hidden />} body={t('catalog.index.warnings.empty')} />;
  const time = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  return (
    <ul className="flex flex-col gap-2" aria-label={t('catalog.index.report.tabs.warnings')}>
      {report.warnings.map((w, i) => (
        <li
          key={`${w.at}-${i}`}
          className="grid grid-cols-[auto_72px_minmax(0,1fr)] items-start gap-3 rounded-md border border-border-1 px-3 py-2.5"
          style={{ background: TONE_TINT.warn }}
          data-warning={w.code}
        >
          <TriangleAlert size={14} className="mt-0.5 text-warn" aria-label={t('catalog.run.levels.warn')} />
          <span className="num pt-px text-[11px] text-fg-3">{time.format(Date.parse(w.at))}</span>
          <span className="min-w-0">
            <span className="block text-sm text-fg-1">{w.message}</span>
            <span className="mt-0.5 flex min-w-0 items-center gap-2 text-[11px] text-fg-3">
              <code className="num rounded-sm bg-hover px-1.5 py-px">{w.code}</code>
              {w.path && <code className="num truncate">{w.path}</code>}
            </span>
          </span>
        </li>
      ))}
    </ul>
  );
}
