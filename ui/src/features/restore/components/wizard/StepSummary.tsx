/**
 * Step 5 — "Resumen": a mini-schematic with the lines REVERSED (this Mac → the server, in the
 * server's identity colour, particles travelling back, ⟲ on every line), then what will be
 * written and where, the size, the estimated time and whether a safety backup runs first.
 * The final button lives in the footer of the wizard ("Restaurar", red when destructive).
 */
import { RestoreSpaceNote } from '@/features/alerts/space/RestoreSpaceNote';
import { CircleAlert, Clock, Database, Folder, HardDrive, PencilLine, RotateCcw, ShieldCheck, ShieldOff } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { identityVars, type IdentityTones } from '@/design-system/identity';
import { draw, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Badge } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { HealthDot } from '@/features/schematic/components/HealthDot';
import { MacSilhouette } from '@/features/schematic/components/MacSilhouette';
import type { LocalNodeDto, RestorePreviewDto, ServerDto } from '@/lib/contracts';
import { formatBytes, formatDuration } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { IdentityMark } from '@/shell/IdentityMark';
import { problemKeyPath } from '../../i18n';
import { isDestructive, targetDatabase, type StepId } from '../../model/draft';
import { estimateMs } from '../../model/estimate';
import { formatMoment } from '../../model/format';
import { selectionToSubset } from '../../model/selection';
import '../../restore.css';
import { StepTitle } from './RestoreStepper';
import type { WhereItem } from './StepWhere';

interface Destination {
  key: string;
  /** First grid row (1-based) of its items. */
  start: number;
  server?: ServerDto;
  local?: string;
  items: WhereItem[];
}

export function StepSummary({
  items,
  servers,
  local,
  tones,
  preview,
  safetyBackup,
  pointInTime,
  onEdit,
}: {
  items: readonly WhereItem[];
  servers: readonly ServerDto[];
  local: LocalNodeDto | undefined;
  tones: IdentityTones;
  preview: RestorePreviewDto | undefined;
  safetyBackup: boolean;
  pointInTime: number | null;
  onEdit: (step: StepId) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const destructive = items.some((i) => i.preview?.destructive ?? isDestructive(i.target));
  const safety = preview?.safetyBackup ?? (safetyBackup && destructive);
  const total = preview?.totalBytes ?? items.reduce((s, i) => s + (i.preview?.bytes ?? 0), 0);
  const problems = [preview?.problemKey, ...items.map((i) => i.preview?.problemKey)].filter((k): k is string => Boolean(k));
  const details = items.map((i) => i.preview?.problemDetails).filter(Boolean).join(' · ');

  return (
    <div className="flex flex-col gap-6">
      <StepTitle title={t('restore.wizard.summary.title')} body={t('restore.wizard.summary.body')} />
      <ReverseSchematic items={items} servers={servers} local={local} tones={tones} />

      {problems.length > 0 && (
        <div role="alert" className="flex items-start gap-2.5 rounded-md border border-err/35 bg-tint-err px-4 py-3 text-sm text-fg-1">
          <CircleAlert size={16} className="mt-0.5 shrink-0 text-err" aria-hidden />
          <span>
            <span className="font-semibold text-err">{t('restore.wizard.summary.problem')}: </span>
            {[...new Set(problems)].map((k) => t(problemKeyPath(k))).join(' ')}
            {details && <span className="num mt-1 block text-xs text-fg-3">{details}</span>}
          </span>
        </div>
      )}

      <dl className="divide-y divide-border-1 rounded-lg border border-border-1 bg-bg-2/60">
        {items.map((i) => (
          <ItemRow key={i.lane.planId} item={i} servers={servers} onEdit={() => onEdit('where')} />
        ))}
        <Row label={t('restore.wizard.summary.safety')} onEdit={() => onEdit('safety')}>
          <span className="flex items-center gap-2">
            {safety ? <ShieldCheck size={14} className="text-ok" aria-hidden /> : <ShieldOff size={14} className="text-fg-3" aria-hidden />}
            {safety ? t('restore.wizard.summary.safetyOn') : t('restore.wizard.summary.safetyOff')}
          </span>
        </Row>
        {pointInTime !== null && items.length > 1 && (
          <Row label={t('restore.wizard.summary.pointInTime')} onEdit={() => onEdit('when')}>
            <span className="num">{formatMoment(pointInTime, locale)}</span>
          </Row>
        )}
        <Row label={t('restore.wizard.summary.size')}>
          <span className="flex items-center gap-3">
            <span className="num">{t('restore.wizard.summary.total', { size: formatBytes(total, locale) })}</span>
            <span className="flex items-center gap-1.5 text-fg-2">
              <Clock size={13} aria-hidden />
              {t('restore.wizard.summary.eta', { time: formatDuration(estimateMs(total, safety), locale) })}
            </span>
          </span>
        </Row>
      </dl>
      {destructive && (
        <p className="flex items-center gap-2 text-sm text-fg-2">
          <RotateCcw size={14} className="text-err" aria-hidden />
          {t('restore.wizard.summary.destructive')}
        </p>
      )}
    </div>
  );
}

function Row({ label, children, onEdit }: { label: string; children: ReactNode; onEdit?: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="grid grid-cols-[150px_1fr_auto] items-center gap-4 px-5 py-3">
      <dt className="text-sm text-fg-3">{label}</dt>
      <dd className="min-w-0 text-sm text-fg-1">{children}</dd>
      {onEdit ? (
        <button
          type="button"
          onClick={onEdit}
          aria-label={t('restore.wizard.summary.editStep', { step: label })}
          className="inline-flex w-[72px] items-center justify-end gap-1 text-xs font-medium text-info hover:underline"
        >
          <PencilLine size={12} aria-hidden />
          {t('restore.wizard.summary.edit')}
        </button>
      ) : (
        <span className="w-[72px]" />
      )}
    </div>
  );
}

function ItemRow({ item, servers, onEdit }: { item: WhereItem; servers: readonly ServerDto[]; onEdit: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const tg = item.target;
  const db = item.lane.kind === 'database';
  const source = servers.find((s) => s.planIds.includes(item.lane.planId));
  const subset = tg.kind === 'files' ? selectionToSubset(tg.selection) : [];
  const where =
    tg.kind === 'database'
      ? `${targetDatabase(item.lane, tg)} · ${servers.find((s) => s.id === tg.serverId)?.name ?? ''}`
      : tg.where === 'local'
        ? tg.localPath
        : `${source?.name ?? ''}:${tg.where === 'original' ? item.lane.title : tg.otherPath}`;
  const what =
    tg.kind === 'database'
      ? `${item.lane.title} (${tg.allTables ? t('restore.wizard.summary.allTables') : t('restore.wizard.summary.someTables', { count: tg.tables.length })})`
      : `${item.lane.title} (${subset.length === 0 ? t('restore.wizard.summary.allFiles') : t('restore.wizard.summary.someFiles', { count: subset.length })})`;
  const badge =
    tg.kind === 'database' ? (
      tg.mode === 'replaceExisting' ? (
        <Badge tone="err">{t('restore.wizard.summary.replaces')}</Badge>
      ) : (
        <Badge tone="ok">{t('restore.wizard.summary.creates')}</Badge>
      )
    ) : tg.conflict === 'overwrite' ? (
      <Badge tone="warn">{t('restore.wizard.summary.overwrites')}</Badge>
    ) : (
      <Badge tone="neutral">{t(`restore.conflict.${tg.conflict}`)}</Badge>
    );
  return (
    <Row label={db ? t('restore.wizard.what.database') : t('restore.wizard.what.files')} onEdit={onEdit}>
      <span className="flex min-w-0 items-center gap-3">
        <span className="flex min-w-0 flex-col">
          <span className={cx('truncate', !db && 'num text-[13px]')}>{t('restore.wizard.summary.item', { what, where })}</span>
          <span className="num truncate text-xs text-fg-3">
            {t('restore.wizard.summary.version')} {formatMoment(item.version.createdAt, locale)}
            {item.preview ? ` · ${formatBytes(item.preview.bytes, locale)}` : ''}
          </span>
          <RestoreSpaceNote preview={item.preview} compact />
        </span>
        <span className="ml-auto shrink-0">{badge}</span>
      </span>
    </Row>
  );
}

// ---------------------------------------------------------------------------
// Mini-schematic with reversed lines
// ---------------------------------------------------------------------------

function destinations(items: readonly WhereItem[], servers: readonly ServerDto[], source: ServerDto | undefined): Destination[] {
  const out: Destination[] = [];
  for (const item of items) {
    const tg = item.target;
    const key = tg.kind === 'files' && tg.where === 'local' ? `local:${tg.localPath}` : tg.kind === 'database' ? tg.serverId : (source?.id ?? '');
    const found = out.find((d) => d.key === key);
    if (found) {
      found.items.push(item);
      continue;
    }
    const server = tg.kind === 'database' ? servers.find((s) => s.id === tg.serverId) : tg.where === 'local' ? undefined : source;
    out.push({ key, start: 0, ...(server ? { server } : {}), ...(tg.kind === 'files' && tg.where === 'local' ? { local: tg.localPath } : {}), items: [item] });
  }
  let row = 1;
  for (const d of out) {
    d.start = row;
    row += d.items.length;
  }
  return out;
}

function ReverseSchematic({ items, servers, local, tones }: { items: readonly WhereItem[]; servers: readonly ServerDto[]; local: LocalNodeDto | undefined; tones: IdentityTones }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const source = servers.find((s) => items[0] && s.planIds.includes(items[0].lane.planId));
  const dests = destinations(items, servers, source);
  // Items grouped by destination, so each destination spans its own rows.
  const ordered = dests.flatMap((d) => d.items);
  const rows = items.length;
  const enter = (i: number) => ({
    initial: reduced ? { opacity: 0 } : { opacity: 0, y: 10, scale: 0.97 },
    animate: { opacity: 1, y: 0, scale: 1 },
    transition: reduced ? reducedPreset : { ...spring.soft, delay: i * 0.16 },
  });
  return (
    <figure
      aria-label={t('restore.wizard.summary.title')}
      className="restore-grid relative grid items-stretch gap-y-3 overflow-hidden rounded-lg border border-border-1 px-6 py-6"
      style={{ ...identityVars(tones), gridTemplateColumns: 'minmax(0,1fr) 84px minmax(0,1.25fr) 84px minmax(0,1fr)', gridTemplateRows: `repeat(${rows}, minmax(84px, auto))` }}
      data-testid="reverse-schematic"
    >
      {/* Destinations (left): the server, or a folder of this Mac */}
      {dests.map((d) => {
        const start = d.start;
        return (
          <motion.div key={d.key} {...enter(2)} className="relative flex min-w-0 flex-col justify-center rounded-node border border-border-1 bg-bg-2 p-4 shadow-node" style={{ gridColumn: 1, gridRow: `${start} / span ${d.items.length}` }}>
            {d.server ? (
              <>
                <div className="flex items-center gap-2">
                  <IdentityMark identity={d.server.identity} accesses={d.server.accesses} size={24} />
                  <span className="truncate text-md font-semibold">{d.server.name}</span>
                </div>
                <p className="num mt-1 flex items-center gap-1.5 truncate pl-8 text-xs text-fg-3">
                  <HealthDot health={d.server.health} label={t(`health.${d.server.health}`)} />
                  {d.server.host}
                </p>
              </>
            ) : (
              <>
                <div className="flex items-center gap-2">
                  <span className="grid size-6 place-items-center rounded-full bg-hover text-fg-2">
                    <HardDrive size={13} aria-hidden />
                  </span>
                  <span className="truncate text-sm font-semibold">{t('restore.wizard.summary.local')}</span>
                </div>
                <p className="num mt-1 truncate pl-8 text-xs text-fg-3" title={d.local}>
                  {d.local}
                </p>
              </>
            )}
          </motion.div>
        );
      })}

      {ordered.map((item, i) => {
        const db = item.lane.kind === 'database';
        const Icon = db ? Database : Folder;
        const tg = item.target;
        const title = tg.kind === 'database' ? targetDatabase(item.lane, tg) : tg.where === 'local' ? item.lane.title : tg.where === 'original' ? item.lane.title : tg.otherPath;
        const destructive = item.preview?.destructive ?? isDestructive(tg);
        return (
          <div key={item.lane.planId} className="contents">
            <ReverseLine row={i + 1} column={2} delay={0.55 + i * 0.1} reduced={reduced} />
            <motion.div
              {...enter(1)}
              className="relative flex min-w-0 flex-col justify-center overflow-hidden rounded-node border bg-bg-2 p-4 shadow-node"
              style={{ gridColumn: 3, gridRow: i + 1, borderColor: tones.halo, boxShadow: `0 0 0 1px ${tones.halo}, 0 0 26px -10px ${tones.glow}, var(--shadow-node)` }}
            >
              <span aria-hidden className="absolute top-3 bottom-3 left-0 w-[3px] rounded-r-full" style={{ background: tones.vivid }} />
              <div className="flex items-center gap-3">
                <span className="grid size-9 shrink-0 place-items-center rounded-full" style={{ background: tones.tint, color: tones.vivid }}>
                  <Icon size={16} aria-hidden />
                </span>
                <div className="min-w-0">
                  <p className={cx('truncate font-semibold', db ? 'text-[15px]' : 'num text-[13px]')}>{title}</p>
                  <p className="num truncate text-xs" style={{ color: tones.vivid }}>
                    <RotateCcw size={11} className={cx('mr-1 inline align-[-1px]', !reduced && 'loop-spin-reverse')} aria-hidden />
                    {t('lineState.restoring')}
                    {destructive && <span className="text-fg-3"> · {tg.kind === 'database' ? t('restore.wizard.summary.replaces') : t('restore.wizard.summary.overwrites')}</span>}
                  </p>
                </div>
              </div>
            </motion.div>
            <ReverseLine row={i + 1} column={4} delay={0.3 + i * 0.1} reduced={reduced} />
          </div>
        );
      })}

      {/* Source (right): this Mac, where the versions are */}
      <motion.div {...enter(0)} className="relative flex min-w-0 items-center gap-3 rounded-[20px] border border-border-2 bg-bg-2 p-4 shadow-float" style={{ gridColumn: 5, gridRow: `1 / span ${rows}` }}>
        <MacSilhouette model={local?.model ?? 'mac-mini'} active width={60} />
        <div className="min-w-0">
          <p className="text-xs text-fg-3">{t('restore.wizard.summary.mac')}</p>
          <p className="truncate text-sm font-semibold">{local?.hostName}</p>
          <p className="truncate text-[11px] text-fg-3">{t('restore.wizard.summary.macSub')}</p>
        </div>
      </motion.div>
    </figure>
  );
}

/** A line drawn from the Mac side to the server side, with particles flowing back (← ). */
function ReverseLine({ row, column, delay, reduced }: { row: number; column: number; delay: number; reduced: boolean }) {
  const W = 84;
  return (
    <div className="relative self-center" style={{ gridColumn: column, gridRow: row, width: W, height: 40 }} aria-hidden>
      <svg width={W} height={40} className="absolute inset-0 overflow-visible">
        <motion.path
          d={`M${W} 20 L6 20`}
          stroke="var(--id-vivid)"
          strokeWidth={2.5}
          strokeLinecap="round"
          fill="none"
          style={{ filter: 'drop-shadow(0 0 4px var(--id-glow))' }}
          initial={{ pathLength: reduced ? 1 : 0, opacity: reduced ? 0 : 1 }}
          animate={{ pathLength: 1, opacity: 1 }}
          transition={reduced ? reducedPreset : { ...draw, delay }}
        />
        <motion.path
          d="M10 15 L4 20 L10 25"
          stroke="var(--id-vivid)"
          strokeWidth={2.5}
          strokeLinecap="round"
          strokeLinejoin="round"
          fill="none"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={reduced ? reducedPreset : { duration: 0.2, delay: delay + draw.duration }}
        />
      </svg>
      {!reduced &&
        [0, 0.7, 1.4].map((d) => (
          <span
            key={d}
            className="restore-particle absolute top-0 left-0 size-[5px] rounded-full"
            style={{ offsetPath: `path('M${W - 2} 20 L8 20')`, animationDelay: `${delay + draw.duration + d}s` }}
          />
        ))}
    </div>
  );
}
