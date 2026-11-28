/**
 * The dialog before exploring a version (SDD §14.13): the estimated size of the temporary
 * database and what to convert — every table or some, whole or a sample, with or without the
 * indexes — from the index of the version (rows and sizes), next to the free space.
 */
import { Database, HardDrive, Layers, ListChecks, Search, Telescope, TriangleAlert } from 'lucide-react';
import { useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Checkbox, Dialog, NumberField, Segmented, Skeleton, Switch, TextInput } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import type { ExplorerPreviewDto } from '@/lib/contracts-explorer';
import { errorCode, errorText } from '@/lib/errors';
import { formatBytes, formatDateTime, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useExplorerPreview, useOpenExplorer } from '@/lib/ipc-explorer';
import { askUnlockIfLocked } from '@/features/destinations/unlock';
import { useToasts } from '@/shell/toasts';
import { estimateBytes, lacksSpace, tableEstimate } from '../model/estimate';
import { useExplorerUi } from '../store';

const DEFAULT_SAMPLE = 10_000;

export function PrepareDialog() {
  const { t } = useTranslation();
  const versionId = useExplorerUi((s) => s.prepare);
  const close = useExplorerUi((s) => s.closePrepare);
  const preview = useExplorerPreview(versionId);
  const data = preview.data;
  const title = data ? t('explorer.prepare.title', { task: data.version.planName }) : t('explorer.entry.open');
  return (
    <Dialog
      open={versionId !== null}
      onOpenChange={(o) => !o && close()}
      title={title}
      description={data ? <Subtitle preview={data} /> : t('explorer.prepare.loading')}
      icon={<Telescope size={17} aria-hidden />}
      size="lg"
    >
      {preview.isError ? (
        <Problem text={errorText(t, preview.error)} />
      ) : !data ? (
        <div className="flex flex-col gap-3" aria-busy aria-label={t('explorer.prepare.loading')}>
          <Skeleton className="h-20 w-full" />
          <Skeleton className="h-48 w-full" />
        </div>
      ) : (
        <PrepareForm key={data.version.versionId} preview={data} onDone={close} />
      )}
    </Dialog>
  );
}

function Subtitle({ preview }: { preview: ExplorerPreviewDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const v = preview.version;
  return <>{t('explorer.prepare.description', { server: v.serverName, database: v.database ?? v.planName, date: formatDateTime(v.createdAt, locale) })}</>;
}

function Problem({ text }: { text: string }) {
  const { t } = useTranslation();
  return (
    <div role="alert" className="flex items-start gap-3 rounded-md border border-warn/35 bg-tint-warn px-4 py-3 text-sm text-fg-1">
      <TriangleAlert size={16} className="mt-0.5 shrink-0 text-warn" aria-hidden />
      <span>
        <span className="block font-medium">{t('explorer.prepare.errorTitle')}</span>
        <span className="text-fg-2">{text}</span>
      </span>
    </div>
  );
}

function PrepareForm({ preview, onDone }: { preview: ExplorerPreviewDto; onDone: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const openWindow = useExplorerUi((s) => s.openWindow);
  const open = useOpenExplorer();
  const toast = useToasts((s) => s.push);
  const [mode, setMode] = useState<'all' | 'some'>('all');
  const [picked, setPicked] = useState<Set<string>>(() => new Set(preview.tables.map((x) => x.name)));
  const [rows, setRows] = useState<'full' | 'sample'>(() => (preview.estimatedBytes > 512 * 1024 * 1024 ? 'sample' : 'full'));
  const [sample, setSample] = useState(DEFAULT_SAMPLE);
  const [indexes, setIndexes] = useState(false);
  const [query, setQuery] = useState('');

  if (!preview.supported) {
    return <Problem text={t(`explorer.entry.disabled.${preview.unsupportedReason === 'notDatabase' || preview.unsupportedReason === 'unavailable' ? preview.unsupportedReason : 'engine'}`)} />;
  }
  const choice = { tables: mode === 'all' ? null : [...picked], sampleRows: rows === 'sample' ? sample : null };
  const estimate = estimateBytes(preview, choice);
  const noSpace = lacksSpace(preview, choice);
  const nothing = mode === 'some' && picked.size === 0;
  const engine = preview.version.engine === 'postgres' ? 'PostgreSQL' : 'MySQL';

  const submit = () =>
    open.mutate(
      {
        versionId: preview.version.versionId,
        ...(choice.tables ? { tables: choice.tables } : {}),
        ...(choice.sampleRows !== null ? { sampleRows: choice.sampleRows } : {}),
        createIndexes: indexes,
      },
      {
        onSuccess: (id) => {
          openWindow(id);
          onDone();
        },
        onError: (e) => {
          // An encrypted version: unlock its destination, then open it again.
          if (askUnlockIfLocked(e, submit)) return;
          toast({ tone: 'err', text: errorCode(e) === 'insufficient_space' ? t('explorer.prepare.insufficientSpace') : t('toast.commandFailed', { message: errorText(t, e) }) });
        },
      },
    );

  return (
    <div className="flex flex-col gap-5">
      {preview.openExplorerId && (
        <div className="flex items-center gap-3 rounded-md border border-info/35 bg-tint-info px-3.5 py-2.5 text-sm text-fg-1">
          <Layers size={15} className="shrink-0 text-info" aria-hidden />
          <span className="flex-1">{t('explorer.prepare.reuse')}</span>
          <Button
            size="sm"
            onClick={() => {
              if (preview.openExplorerId) openWindow(preview.openExplorerId);
              onDone();
            }}
          >
            {t('explorer.prepare.reuseAction')}
          </Button>
        </div>
      )}

      <div className="grid grid-cols-3 gap-3" data-testid="explore-cards">
        <SizeCard icon={<Database size={15} aria-hidden />} label={t('explorer.prepare.cards.dump')} value={formatBytes(preview.version.dumpBytes, locale)} hint={t('explorer.prepare.cards.dumpHint', { engine })} />
        <SizeCard
          icon={<Telescope size={15} aria-hidden />}
          label={t('explorer.prepare.cards.estimate')}
          value={`≈ ${formatBytes(estimate, locale)}`}
          hint={t('explorer.prepare.cards.estimateHint')}
          tone={noSpace ? 'err' : 'accent'}
          testId="explore-estimate"
        />
        <SizeCard
          icon={<HardDrive size={15} aria-hidden />}
          label={t('explorer.prepare.cards.free')}
          value={preview.freeBytes !== undefined ? formatBytes(preview.freeBytes, locale) : '—'}
          hint={t('explorer.prepare.cards.freeHint')}
          bar={preview.freeBytes ? Math.min(1, estimate / preview.freeBytes) : undefined}
        />
      </div>

      {!preview.hasIndex && <p className="rounded-md bg-hover px-3.5 py-2.5 text-sm text-fg-2">{t('explorer.prepare.noIndex')}</p>}

      {preview.tables.length > 0 && (
        <section aria-label={t('explorer.prepare.tables.label')} className="flex flex-col gap-2.5">
          <div className="flex items-center justify-between gap-3">
            <h3 className="text-sm font-medium text-fg-1">{t('explorer.prepare.tables.label')}</h3>
            <Segmented
              size="sm"
              label={t('explorer.prepare.tables.label')}
              value={mode}
              onChange={setMode}
              options={[
                { value: 'all', label: t('explorer.prepare.tables.all', { count: preview.tables.length }) },
                { value: 'some', label: t('explorer.prepare.tables.some'), icon: <ListChecks size={13} aria-hidden /> },
              ]}
            />
          </div>
          {mode === 'some' && (
            <TablePicker
              preview={preview}
              picked={picked}
              onPicked={setPicked}
              query={query}
              onQuery={setQuery}
              sample={rows === 'sample' ? sample : null}
            />
          )}
        </section>
      )}

      <section className="grid grid-cols-[1fr_auto] items-start gap-x-4 gap-y-2">
        <div>
          <h3 className="text-sm font-medium text-fg-1">{t('explorer.prepare.rows.label')}</h3>
          <p className="mt-0.5 text-xs text-fg-3">
            {rows === 'sample' ? t('explorer.prepare.rows.sampleHint', { rows: formatNumber(sample, locale) }) : t('explorer.prepare.rows.fullHint')}
          </p>
        </div>
        <div className="flex items-center gap-2">
          {rows === 'sample' && (
            <NumberField value={sample} onChange={(n) => setSample(Math.max(1, Math.round(n)))} min={1} max={10_000_000} step={1_000} label={t('explorer.prepare.rows.sampleLabel')} className="w-32" />
          )}
          <Segmented
            size="sm"
            label={t('explorer.prepare.rows.label')}
            value={rows}
            onChange={setRows}
            options={[
              { value: 'full', label: t('explorer.prepare.rows.full') },
              { value: 'sample', label: t('explorer.prepare.rows.sample') },
            ]}
          />
        </div>
        <div>
          <h3 className="text-sm font-medium text-fg-1">{t('explorer.prepare.indexes')}</h3>
          <p className="mt-0.5 text-xs text-fg-3">{t('explorer.prepare.indexesHint')}</p>
        </div>
        <div className="pt-1">
          <Switch checked={indexes} onCheckedChange={setIndexes} label={t('explorer.prepare.indexes')} />
        </div>
      </section>

      {preview.views + preview.routines + preview.triggers > 0 && (
        <p className="text-xs leading-relaxed text-fg-3">{t('explorer.prepare.objects', { views: preview.views, routines: preview.routines, triggers: preview.triggers })}</p>
      )}

      {noSpace && preview.freeBytes !== undefined && (
        <p role="alert" className="flex items-start gap-2 rounded-md border border-err/35 bg-tint-err px-3.5 py-2.5 text-sm text-fg-1">
          <TriangleAlert size={15} className="mt-0.5 shrink-0 text-err" aria-hidden />
          {t('explorer.prepare.noSpace', { needed: formatBytes(estimate, locale), free: formatBytes(preview.freeBytes, locale) })}
        </p>
      )}

      <div className="flex items-center justify-between gap-3 border-t border-border-1 pt-4">
        <span className="max-w-[60%] text-[11px] leading-snug text-fg-3">{t('explorer.badgeHint')}</span>
        <div className="flex gap-2">
          <Button variant="ghost" onClick={onDone}>
            {t('explorer.prepare.cancel')}
          </Button>
          <Button variant="primary" icon={<Telescope size={14} aria-hidden />} disabled={noSpace || nothing || open.isPending} onClick={submit} data-autofocus>
            {open.isPending ? t('explorer.prepare.submitting') : t('explorer.prepare.submit')}
          </Button>
        </div>
      </div>
    </div>
  );
}

function SizeCard({
  icon,
  label,
  value,
  hint,
  tone,
  bar,
  testId,
}: {
  icon: ReactNode;
  label: string;
  value: string;
  hint: string;
  tone?: 'accent' | 'err';
  bar?: number | undefined;
  testId?: string;
}) {
  return (
    <div className="flex flex-col gap-1 rounded-md border border-border-1 bg-bg-2 px-3.5 py-3" data-testid={testId}>
      <span className="flex items-center gap-1.5 text-xs text-fg-3">
        {icon}
        {label}
      </span>
      <span className={cx('num text-xl font-semibold tracking-tight', tone === 'err' ? 'text-err' : tone === 'accent' ? 'text-accent' : 'text-fg-1')}>{value}</span>
      <span className="text-[11px] text-fg-3">{hint}</span>
      {bar !== undefined && (
        <span className="mt-1 h-1 overflow-hidden rounded-full bg-hover" aria-hidden>
          <span className={cx('block h-full origin-left rounded-full', bar > 0.9 ? 'bg-err' : bar > 0.6 ? 'bg-warn' : 'bg-accent')} style={{ transform: `scaleX(${Math.max(0.02, bar)})` }} />
        </span>
      )}
    </div>
  );
}

function TablePicker({
  preview,
  picked,
  onPicked,
  query,
  onQuery,
  sample,
}: {
  preview: ExplorerPreviewDto;
  picked: Set<string>;
  onPicked: (s: Set<string>) => void;
  query: string;
  onQuery: (q: string) => void;
  sample: number | null;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const shown = useMemo(() => preview.tables.filter((x) => x.name.toLowerCase().includes(query.trim().toLowerCase())), [preview.tables, query]);
  const max = Math.max(1, ...preview.tables.map((x) => x.estimatedBytes));
  const toggle = (name: string, on: boolean) => {
    const next = new Set(picked);
    if (on) next.add(name);
    else next.delete(name);
    onPicked(next);
  };
  return (
    <div className="rounded-md border border-border-1 bg-bg-2">
      <div className="flex items-center gap-2 border-b border-border-1 px-3 py-2">
        <TextInput value={query} onChange={(e) => onQuery(e.target.value)} placeholder={t('explorer.prepare.tables.search')} aria-label={t('explorer.prepare.tables.search')} leading={<Search size={13} />} className="flex-1" />
        <Button size="sm" variant="ghost" onClick={() => onPicked(new Set(preview.tables.map((x) => x.name)))}>
          {t('explorer.prepare.tables.selectAll')}
        </Button>
        <Button size="sm" variant="ghost" onClick={() => onPicked(new Set())}>
          {t('explorer.prepare.tables.selectNone')}
        </Button>
      </div>
      <ul className="max-h-56 overflow-y-auto py-1" data-testid="explore-tables">
        {shown.length === 0 && <li className="px-3 py-4 text-center text-sm text-fg-3">{t('explorer.prepare.tables.empty')}</li>}
        {shown.map((x) => {
          const on = picked.has(x.name);
          const bytes = tableEstimate(x, sample);
          return (
            <li key={x.name}>
              <label className={cx('flex cursor-default items-center gap-3 px-3 py-1.5 hover:bg-hover', !on && 'opacity-60')}>
                <Checkbox checked={on} onChange={(c) => toggle(x.name, c)} label={x.name} />
                <span className="num min-w-0 flex-1 truncate text-[13px] text-fg-1">{x.name}</span>
                <span className="num w-28 text-right text-xs text-fg-3">
                  {x.rows !== undefined ? t('explorer.prepare.tables.rows', { rows: formatNumber(sample !== null ? Math.min(sample, x.rows) : x.rows, locale) }) : t('explorer.prepare.tables.noRows')}
                </span>
                <span className="relative h-1.5 w-20 overflow-hidden rounded-full bg-hover" aria-hidden>
                  <span className="absolute inset-y-0 left-0 w-full origin-left rounded-full bg-info/70" style={{ transform: `scaleX(${Math.max(0.03, bytes / max)})` }} />
                </span>
                <span className="num w-16 text-right text-xs text-fg-2">{formatBytes(bytes, locale)}</span>
              </label>
            </li>
          );
        })}
      </ul>
      <p className="border-t border-border-1 px-3 py-1.5 text-[11px] text-fg-3">{t('explorer.prepare.tables.selected', { count: picked.size, total: preview.tables.length })}</p>
    </div>
  );
}
