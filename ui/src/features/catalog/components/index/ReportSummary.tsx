/**
 * "Resumen" of a version report: cards (contents, sizes, duration, warnings, trigger), who made
 * it (computer, server, task), the phases as one proportional bar and, for files, the tree
 * (by type, by status, the largest files); for databases, the largest tables.
 */
import { CalendarClock, Database, FileArchive, Folder, Hand, History, Link2, ListX, Monitor, RotateCcw, Server, TriangleAlert } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { draw, reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ReportPhaseDto, VersionReportDto, VersionTrigger } from '@/lib/contracts';
import { formatBytes, formatDateTime, formatDuration, formatNumber, formatPercent } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { asRunPhase, asTrigger, phaseColor } from '../../model/index-format';
import { savings } from '../../model/rows';
import { EmptyNote, FileStatusBadge, HashChip, SectionTitle } from './bits';
import { DedupStatsList } from '@/features/incremental/components/DedupStatsList';

const TRIGGER_ICON: Record<VersionTrigger, typeof Hand> = { scheduled: CalendarClock, manual: Hand, retry: RotateCcw };

export function ReportSummary({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-6">
      {!report.hasIndex && (
        <EmptyNote
          icon={<History size={16} aria-hidden />}
          title={t('catalog.index.report.noIndex.title')}
          body={t('catalog.index.report.noIndex.body')}
        />
      )}
      <Cards report={report} />
      {report.hasIndex ? <Origin report={report} /> : <Stored report={report} />}
      {report.dedup && <Deduplication report={report} />}
      {report.phases.length > 0 && <Phases phases={report.phases} total={report.summary.durationMs} />}
      {report.tree && <Tree report={report} />}
      {report.ignore && <Exclusions report={report} />}
      {report.tables.length > 0 && <LargestTables report={report} />}
    </div>
  );
}

function Card({ label, children, foot }: { label: string; children: ReactNode; foot?: ReactNode }) {
  return (
    <div className="min-w-0 rounded-md border border-border-1 bg-bg-2 px-4 py-3">
      <p className="text-[11px] text-fg-3">{label}</p>
      <div className="num mt-1 truncate text-md font-semibold tracking-[-0.01em] text-fg-1">{children}</div>
      {foot && <div className="mt-1.5 text-[11px] text-fg-3">{foot}</div>}
    </div>
  );
}

function Cards({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const s = report.summary;
  const save = savings(s.originalBytes, s.storedBytes);
  const trigger = asTrigger(s.trigger);
  const TriggerIcon = trigger ? TRIGGER_ICON[trigger] : CalendarClock;
  const attempt = report.phases[0]?.attempt;
  return (
    <div className="grid grid-cols-5 gap-3" data-testid="report-cards">
      <Card label={t('catalog.index.report.cards.contents')} foot={s.kind === 'database' ? t('catalog.filters.kinds.database') : t('catalog.filters.kinds.files')}>
        <span className="font-sans" title={s.contents}>
          {s.contents}
        </span>
      </Card>
      <Card
        label={t('catalog.index.report.cards.size')}
        foot={
          <span className="flex items-center gap-2">
            <span className="h-1 w-14 overflow-hidden rounded-full bg-[var(--ring-track)]" aria-hidden>
              <motion.span
                className="block h-full origin-left rounded-full bg-ok"
                initial={{ scaleX: reduced ? save : 0 }}
                animate={{ scaleX: save }}
                transition={reduced ? reducedPreset : smooth}
              />
            </span>
            {t('catalog.index.report.cards.saving', { percent: formatPercent(save, locale) })}
          </span>
        }
      >
        {formatBytes(s.originalBytes, locale)} <span className="text-fg-3">→</span> {formatBytes(s.storedBytes, locale)}
      </Card>
      <Card label={t('catalog.index.report.cards.duration')} foot={s.finishedAt ? formatDateTime(s.finishedAt, locale) : undefined}>
        {formatDuration(s.durationMs, locale)}
      </Card>
      <Card label={t('catalog.index.report.cards.warnings')}>
        <span className={cx('inline-flex items-center gap-1.5', s.warnings > 0 ? 'text-warn' : 'text-fg-1')}>
          {s.warnings > 0 && <TriangleAlert size={14} aria-hidden />}
          {s.warnings > 0 ? t('catalog.index.warnings.count', { count: s.warnings }) : t('catalog.index.report.cards.noWarnings')}
        </span>
      </Card>
      <Card
        label={t('catalog.index.report.cards.trigger')}
        foot={attempt !== undefined ? t('catalog.index.report.cards.attempt', { count: attempt }) : undefined}
      >
        <span className="inline-flex items-center gap-1.5 font-sans">
          <TriggerIcon size={14} aria-hidden className="text-fg-3" />
          {trigger ? t(`panel.version.trigger.${trigger}`) : s.trigger}
        </span>
      </Card>
    </div>
  );
}

function Facts({ icon, title, rows }: { icon: ReactNode; title: string; rows: [string, ReactNode][] }) {
  return (
    <section className="min-w-0 rounded-md border border-border-1 bg-bg-2 px-4 py-3" aria-label={title}>
      <p className="mb-2 flex items-center gap-2 text-xs font-semibold text-fg-1">
        <span className="text-fg-3">{icon}</span>
        {title}
      </p>
      <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5">
        {rows.map(([k, v]) => (
          <div key={k} className="contents">
            <dt className="text-[11px] leading-5 text-fg-3">{k}</dt>
            <dd className="num min-w-0 truncate text-xs leading-5 text-fg-1">{v}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

function Origin({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const s = report.summary;
  const host = report.host;
  const server = report.server;
  const dash = <span className="text-fg-3">—</span>;
  return (
    <div className="grid grid-cols-3 gap-3">
      <Facts
        icon={<Monitor size={13} aria-hidden />}
        title={t('catalog.index.report.facts.host')}
        rows={[
          [t('catalog.index.report.facts.host'), <span className="font-sans">{host?.name ?? '—'}</span>],
          [t('catalog.index.report.facts.system'), host ? `${host.os}${host.osVersion ? ` ${host.osVersion}` : ''}` : dash],
          [t('catalog.index.report.facts.model'), <span className="font-sans">{host?.model ?? '—'}</span>],
          [t('catalog.index.report.facts.app'), s.appVersion ?? dash],
          [t('catalog.index.report.facts.format'), report.formatVersion !== undefined ? `v${report.formatVersion}` : dash],
        ]}
      />
      <Facts
        icon={<Server size={13} aria-hidden />}
        title={t('catalog.index.report.facts.server')}
        rows={[
          [t('catalog.index.report.facts.server'), <span className="font-sans">{server?.name ?? s.serverName}</span>],
          [t('catalog.index.report.facts.address'), server?.host ?? dash],
          [t('catalog.index.report.facts.group'), <span className="font-sans">{server?.groupName ?? '—'}</span>],
          [t('catalog.index.report.facts.access'), server ? `${server.accessKind}${server.serverVersion ? ` · ${server.serverVersion}` : ''}` : dash],
          [t('catalog.index.report.facts.latency'), server?.latencyMs !== undefined ? `${formatNumber(server.latencyMs, locale)} ms` : dash],
        ]}
      />
      <Facts
        icon={s.kind === 'database' ? <Database size={13} aria-hidden /> : <Folder size={13} aria-hidden />}
        title={t('catalog.index.report.facts.task')}
        rows={[
          [t('catalog.index.report.facts.task'), <span className="font-sans">{s.planName}</span>],
          [t('catalog.index.report.facts.compression'), s.compression ?? dash],
          [t('catalog.index.report.facts.encryption'), <span className="font-sans">{s.encryption ?? t('catalog.index.report.facts.notEncrypted')}</span>],
          [t('catalog.index.report.facts.sha'), <HashChip sha={s.sha256} label={t('catalog.version.copyHash')} className="-ml-1" />],
          [t('catalog.index.report.facts.contentSha'), <HashChip sha={s.sha256OfContent} label={t('catalog.version.copyHash')} className="-ml-1" />],
        ]}
      />
    </div>
  );
}

/** What the catalog knows of a version without index: where it is and its fingerprint. */
function Stored({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const s = report.summary;
  return (
    <div className="grid grid-cols-2 gap-3">
      <Facts
        icon={s.kind === 'database' ? <Database size={13} aria-hidden /> : <Folder size={13} aria-hidden />}
        title={t('catalog.index.report.facts.task')}
        rows={[
          [t('catalog.index.report.facts.task'), <span className="font-sans">{s.planName}</span>],
          [t('catalog.index.report.facts.server'), <span className="font-sans">{s.serverName}</span>],
          [t('catalog.index.report.facts.compression'), s.compression ?? '—'],
        ]}
      />
      <Facts
        icon={<FileArchive size={13} aria-hidden />}
        title={t('catalog.index.report.facts.file')}
        rows={[
          [t('catalog.index.report.facts.file'), s.file],
          [t('catalog.index.report.facts.sha'), <HashChip sha={s.sha256} label={t('catalog.version.copyHash')} className="-ml-1" />],
        ]}
      />
    </div>
  );
}

/** The run as one proportional bar of its phases (colours `--phase-*`), drawn left to right. */
function Phases({ phases, total }: { phases: ReportPhaseDto[]; total: number }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const sum = Math.max(1, phases.reduce((acc, p) => acc + p.durationMs, 0), total);
  const label = (p: string) => {
    const known = asRunPhase(p);
    return known ? t(`phase.${known}`) : p;
  };
  return (
    <section aria-label={t('catalog.index.report.phases')}>
      <SectionTitle aside={formatDuration(total, locale)}>{t('catalog.index.report.phases')}</SectionTitle>
      <div className="flex h-3 w-full gap-[2px] overflow-hidden rounded-full bg-[var(--ring-track)]">
        {phases.map((p, i) => (
          <motion.span
            key={`${p.phase}-${i}`}
            role="img"
            aria-label={t('catalog.index.report.phaseAria', { phase: label(p.phase), duration: formatDuration(p.durationMs, locale) })}
            className="h-full origin-left"
            style={{ width: `${(p.durationMs / sum) * 100}%`, minWidth: 3, background: p.outcome === 'failed' ? 'var(--line-err)' : phaseColor(p.phase) }}
            initial={reduced ? { opacity: 0 } : { scaleX: 0 }}
            animate={{ scaleX: 1, opacity: 1 }}
            transition={reduced ? reducedPreset : { ...draw, delay: i * stagger.nodes * 2 }}
          />
        ))}
      </div>
      <ul className="mt-3 grid grid-cols-4 gap-x-6 gap-y-1.5">
        {phases.map((p, i) => (
          <li key={`${p.phase}-${i}`} className="flex items-center gap-2 text-xs">
            <span className="size-2 shrink-0 rounded-full" style={{ background: phaseColor(p.phase) }} aria-hidden />
            <span className="min-w-0 flex-1 truncate text-fg-2">{label(p.phase)}</span>
            <span className="num text-fg-3">{formatDuration(p.durationMs, locale)}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** Horizontal bars of `value / max`, scaled in from the left (transform only). */
function Bars({ items }: { items: { key: string; label: ReactNode; value: number; text: string; aria: string }[] }) {
  const { reduced } = useMotionPreference();
  const max = Math.max(1, ...items.map((i) => i.value));
  return (
    <ul className="flex flex-col gap-2">
      {items.map((item, i) => (
        <li key={item.key} className="grid grid-cols-[minmax(0,140px)_1fr_76px] items-center gap-3" aria-label={item.aria}>
          <span className="num truncate text-xs text-fg-2">{item.label}</span>
          <span className="h-2 overflow-hidden rounded-full bg-[var(--ring-track)]" aria-hidden>
            <motion.span
              className="block h-full origin-left rounded-full bg-info"
              initial={reduced ? { opacity: 0, scaleX: item.value / max } : { scaleX: 0 }}
              animate={{ scaleX: item.value / max, opacity: 1 }}
              transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(i, stagger.listMax) * stagger.list }}
            />
          </span>
          <span className="num text-right text-xs text-fg-3">{item.text}</span>
        </li>
      ))}
    </ul>
  );
}

/** An incremental version (ADR-013): what it read, reused and added. */
function Deduplication({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation('incremental');
  if (!report.dedup) return null;
  return (
    <section className="flex flex-col" data-testid="report-dedup">
      <SectionTitle aside={`${t('report.key')} ${report.dedup.keyId}`}>{t('report.title')}</SectionTitle>
      <div className="rounded-md border border-border-1 bg-bg-2 px-4 py-3">
        <DedupStatsList stats={report.dedup} showTitle={false} />
      </div>
    </section>
  );
}

/** What the `.arkaignore` files of the source left out of this copy (SDD §6.3.2). */
function Exclusions({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const ignore = report.ignore;
  if (!ignore) return null;
  return (
    <section aria-label={t('catalog.index.report.ignore.title')} className="flex flex-col gap-3" data-testid="report-ignore">
      <SectionTitle>{t('catalog.index.report.ignore.title')}</SectionTitle>
      <div className="rounded-md border border-border-1 bg-bg-2 px-4 py-3 text-xs">
        <p className="flex items-center gap-2 text-sm text-fg-1">
          <ListX size={14} aria-hidden className="shrink-0 text-fg-3" />
          <span>
            {t('catalog.index.report.ignore.summary', {
              files: t('catalog.index.report.ignore.files', { count: ignore.ignoredFiles }),
              size: formatBytes(ignore.ignoredBytes, locale),
              by: t('catalog.index.report.ignore.by', { count: ignore.files.length }),
            })}
            {ignore.ignoredDirs > 0 && t('catalog.index.report.ignore.dirs', { count: ignore.ignoredDirs })}
          </span>
        </p>
        <ul className="mt-3 flex flex-col gap-2 border-t border-border-1 pt-3">
          {ignore.files.map((f) => (
            <li key={f.path} className="flex flex-col gap-1">
              <span className="flex items-center gap-2">
                <span className="num text-fg-1">{f.path}</span>
                <span className="text-fg-3">{t('catalog.index.report.ignore.rules', { count: f.rules.length })}</span>
                <HashChip sha={f.sha256} label={f.path} />
              </span>
              <span className="flex flex-wrap gap-1">
                {f.rules.map((r, i) => (
                  <code key={`${i}:${r}`} className="num rounded-[4px] bg-hover px-1.5 py-0.5 text-[11px] text-fg-2">
                    {r}
                  </code>
                ))}
              </span>
            </li>
          ))}
        </ul>
      </div>
    </section>
  );
}

function Tree({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const tree = report.tree;
  if (!tree) return null;
  return (
    <section aria-label={t('catalog.index.report.tree.title')} className="flex flex-col gap-4">
      <SectionTitle
        aside={
          <span className="inline-flex items-center gap-3">
            <span>{t('catalog.index.report.tree.files', { count: tree.files, formatted: formatNumber(tree.files, locale) })}</span>
            <span>{t('catalog.index.report.tree.dirs', { count: tree.directories })}</span>
            {tree.symlinks > 0 && (
              <span className="inline-flex items-center gap-1">
                <Link2 size={11} aria-hidden />
                {t('catalog.index.report.tree.links', { count: tree.symlinks })}
              </span>
            )}
            <span className="num">{formatBytes(tree.bytes, locale)}</span>
          </span>
        }
      >
        {t('catalog.index.report.tree.title')}
      </SectionTitle>
      <div className="grid grid-cols-2 gap-6">
        <div className="min-w-0 rounded-md border border-border-1 bg-bg-2 px-4 py-3">
          <p className="mb-3 text-xs font-medium text-fg-2">{t('catalog.index.report.tree.byType')}</p>
          <Bars
            items={tree.byType.map((b) => {
              const type = b.label === 'sin extensión' ? t('catalog.index.report.tree.noExt') : b.label;
              const files = t('catalog.index.report.tree.files', { count: b.items ?? 0 });
              return { key: b.label, label: type, value: b.bytes, text: formatBytes(b.bytes, locale), aria: t('catalog.index.report.tree.typeAria', { type, size: formatBytes(b.bytes, locale), files }) };
            })}
          />
          <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-border-1 pt-3">
            <span className="mr-1 text-[11px] text-fg-3">{t('catalog.index.report.tree.byStatus')}</span>
            {tree.byStatus.map((s) => (
              <span key={s.status} className="inline-flex items-center gap-1.5">
                <FileStatusBadge status={s.status} />
                <span className="num text-[11px] text-fg-3">{formatNumber(s.count, locale)}</span>
              </span>
            ))}
          </div>
        </div>
        <div className="min-w-0 rounded-md border border-border-1 bg-bg-2 px-4 py-3">
          <p className="mb-3 text-xs font-medium text-fg-2">{t('catalog.index.report.tree.largest')}</p>
          <ol className="flex flex-col gap-1.5">
            {tree.largest.map((f) => {
              const slash = f.path.lastIndexOf('/');
              return (
                <li key={f.path} className="grid grid-cols-[minmax(0,1fr)_76px] items-center gap-3 text-xs" title={f.path}>
                  <span className="num flex min-w-0">
                    <span className="truncate text-fg-3">{slash >= 0 ? f.path.slice(0, slash + 1) : ''}</span>
                    <span className="shrink-0 text-fg-1">{f.path.slice(slash + 1)}</span>
                  </span>
                  <span className="num text-right text-fg-2">{formatBytes(f.size, locale)}</span>
                </li>
              );
            })}
          </ol>
        </div>
      </div>
    </section>
  );
}

function LargestTables({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const top = [...report.tables]
    .sort((a, b) => (b.dataBytes ?? 0) + (b.indexBytes ?? 0) - ((a.dataBytes ?? 0) + (a.indexBytes ?? 0)))
    .slice(0, 8);
  return (
    <section aria-label={t('catalog.index.report.largestTables')}>
      <SectionTitle aside={t('catalog.index.tables.count', { count: report.tables.length })}>{t('catalog.index.report.largestTables')}</SectionTitle>
      <div className="rounded-md border border-border-1 bg-bg-2 px-4 py-3">
        <Bars
          items={top.map((tb) => {
            const bytes = (tb.dataBytes ?? 0) + (tb.indexBytes ?? 0);
            return {
              key: tb.name,
              label: tb.name,
              value: bytes,
              text: formatBytes(bytes, locale),
              aria: `${tb.name}: ${formatBytes(bytes, locale)} · ${formatNumber(tb.rows ?? 0, locale)} ${t('catalog.index.tables.rows').toLowerCase()}`,
            };
          })}
        />
      </div>
    </section>
  );
}
