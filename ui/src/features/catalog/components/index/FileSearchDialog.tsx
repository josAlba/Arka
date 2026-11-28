/**
 * "Buscar fichero en todas las versiones" (SDD §12.3): text or glob, optionally only one task or
 * server, results grouped by version (newest first) with a "changed" marker per match, and a
 * mini timeline per path where its fingerprint changes stand out.
 */
import { Equal, FileDiff, FileSearch, FileText, History, Regex, Search, TriangleAlert, Type } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { Dialog, IconButton, Segmented, Skeleton, TextInput } from '@/design-system/primitives';
import { TONE_TINT } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { SearchFilesDto, SearchGroupDto } from '@/lib/contracts';
import { formatBytes, formatDateTime, formatShortDate } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useSearchFiles } from '@/lib/ipc';
import { LoadError } from '@/shell/LoadError';
import { useDebounced } from '../../hooks/useDebounced';
import { timelineAxis } from '../../model/index-format';
import { buildSearch, globIsValid, type SearchMode as Mode, type SearchScope as Scope } from '../../model/search';
import { useCatalogUi, type FileSearchContext } from '../../store';
import { EmptyNote, FileStatusBadge, HashChip, SectionTitle } from './bits';
import { MiniTimeline } from './MiniTimeline';

export function FileSearchDialog() {
  const { t } = useTranslation();
  const context = useCatalogUi((s) => s.fileSearch);
  const open = useCatalogUi((s) => s.openFileSearch);
  return (
    <Dialog
      open={context !== null}
      onOpenChange={(o) => !o && open(null)}
      size="sheet"
      icon={<FileSearch size={17} />}
      title={t('catalog.index.search.title')}
      description={t('catalog.index.search.description')}
    >
      {context && <SearchBody context={context} />}
    </Dialog>
  );
}

function SearchBody({ context }: { context: FileSearchContext }) {
  const { t } = useTranslation();
  const [mode, setMode] = useState<Mode>('text');
  const [text, setText] = useState('');
  const [scope, setScope] = useState<Scope>(context.planId ? 'plan' : context.serverId ? 'server' : 'all');
  const debounced = useDebounced(text, 250);
  const req = useMemo(() => buildSearch(debounced, mode, scope, context), [debounced, mode, scope, context]);
  const q = useSearchFiles(req);
  const invalid = mode === 'glob' && text.trim() !== '' && !globIsValid(text.trim());

  const scopes = [
    { value: 'all' as const, label: t('catalog.index.search.scope.all') },
    ...(context.planId ? [{ value: 'plan' as const, label: context.planName ?? t('catalog.index.search.scope.plan') }] : []),
    ...(context.serverId ? [{ value: 'server' as const, label: context.serverName ?? t('catalog.index.search.scope.server') }] : []),
  ];

  return (
    <div className="flex flex-col gap-5">
      <div className="sticky top-0 z-10 -mx-6 flex flex-wrap items-center gap-3 border-b border-border-1 bg-bg-1 px-6 pb-4">
        <Segmented<Mode>
          value={mode}
          onChange={setMode}
          label={t('catalog.index.search.mode.label')}
          options={[
            { value: 'text', label: t('catalog.index.search.mode.text'), icon: <Type size={12} aria-hidden /> },
            { value: 'glob', label: t('catalog.index.search.mode.glob'), icon: <Regex size={12} aria-hidden /> },
          ]}
        />
        <TextInput
          className="min-w-[280px] flex-1"
          type="search"
          mono
          data-autofocus
          aria-label={t('catalog.index.search.input')}
          aria-invalid={invalid || undefined}
          placeholder={mode === 'glob' ? t('catalog.index.search.globPlaceholder') : t('catalog.index.search.placeholder')}
          value={text}
          onChange={(e) => setText(e.target.value)}
          leading={<Search size={13} />}
        />
        {scopes.length > 1 && <Segmented<Scope> value={scope} onChange={setScope} label={t('catalog.index.search.scope.label')} options={scopes} />}
        {invalid && (
          <p className="flex w-full items-center gap-1.5 text-xs text-err">
            <TriangleAlert size={12} aria-hidden />
            {t('catalog.index.search.invalidGlob')}
          </p>
        )}
      </div>
      {req === null ? (
        <EmptyNote icon={<FileSearch size={16} aria-hidden />} body={t('catalog.index.search.idle')} />
      ) : q.isError && !q.data ? (
        <LoadError error={q.error} onRetry={() => void q.refetch()} />
      ) : !q.data ? (
        <div className="flex flex-col gap-3" aria-busy>
          <Skeleton className="h-28 w-full" />
          <Skeleton className="h-40 w-full" />
        </div>
      ) : (
        <Results res={q.data} stale={q.isPlaceholderData} />
      )}
    </div>
  );
}

function Results({ res, stale }: { res: SearchFilesDto; stale: boolean }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const openReport = useCatalogUi((s) => s.openReport);
  const axis = useMemo(() => timelineAxis(res.timelines), [res.timelines]);
  const pick = (versionId: string) => openReport(versionId, 'files');
  return (
    <div className={cx('flex flex-col gap-6 transition-opacity duration-150', stale && 'opacity-60')} data-testid="search-results">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm">
        <span className="font-medium text-fg-1">
          {t('catalog.index.search.matches', { count: res.totalMatches })}{' '}
          <span className="font-normal text-fg-3">{t('catalog.index.search.inVersions', { count: res.groups.length })}</span>
        </span>
        {res.versionsWithoutIndex > 0 && (
          <span className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs text-fg-2" style={{ background: TONE_TINT.off }} data-testid="without-index">
            <History size={12} aria-hidden className="text-fg-3" />
            {t('catalog.index.search.withoutIndex', { count: res.versionsWithoutIndex })}
          </span>
        )}
        {res.truncated && (
          <span className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs text-warn" style={{ background: TONE_TINT.warn }} data-testid="truncated">
            <TriangleAlert size={12} aria-hidden />
            {t('catalog.index.search.truncated')}
          </span>
        )}
      </div>

      {res.groups.length === 0 ? (
        <EmptyNote icon={<FileSearch size={16} aria-hidden />} body={t('catalog.index.search.none')} />
      ) : (
        <>
          {axis.rows.length > 0 && (
            <section aria-label={t('catalog.index.search.timelines')}>
              <SectionTitle
                aside={
                  <span className="inline-flex items-center gap-4">
                    <span className="inline-flex items-center gap-1.5">
                      <span className="size-2.5 rounded-full bg-info ring-2 ring-[var(--tint-info)]" aria-hidden />
                      {t('catalog.index.search.legendChanged')}
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                      <span className="size-2 rounded-full border border-fg-3" aria-hidden />
                      {t('catalog.index.search.legendSame')}
                    </span>
                  </span>
                }
              >
                {t('catalog.index.search.timelines')}
              </SectionTitle>
              <div className="rounded-md border border-border-1 bg-bg-2 px-4 py-3">
                <ul className="flex flex-col gap-1">
                  {axis.rows.slice(0, 8).map((row) => {
                    const slash = row.path.lastIndexOf('/');
                    return (
                      <li key={row.path} className="grid grid-cols-[minmax(0,300px)_1fr_88px] items-center gap-4" data-timeline={row.path}>
                        <span className="num flex min-w-0 text-xs" title={row.path}>
                          <span className="truncate text-fg-3">{slash >= 0 ? row.path.slice(0, slash + 1) : ''}</span>
                          <span className="shrink-0 text-fg-1">{row.path.slice(slash + 1)}</span>
                        </span>
                        <MiniTimeline marks={row.marks} onPick={pick} className="mx-2" />
                        <span className={cx('text-right text-xs', row.changes > 0 ? 'text-info' : 'text-fg-3')}>
                          {row.changes > 0 ? t('catalog.index.search.changes', { count: row.changes }) : t('catalog.index.search.noChanges')}
                        </span>
                      </li>
                    );
                  })}
                </ul>
                <div className="num mt-1 grid grid-cols-[minmax(0,300px)_1fr_88px] gap-4 text-[10px] text-fg-3" aria-hidden>
                  <span />
                  <span className="mx-2 flex justify-between">
                    <span>{axis.from ? formatShortDate(new Date(axis.from).toISOString(), locale) : ''}</span>
                    <span>{axis.to ? formatShortDate(new Date(axis.to).toISOString(), locale) : ''}</span>
                  </span>
                  <span />
                </div>
              </div>
            </section>
          )}
          <section aria-label={t('catalog.index.search.groups')}>
            <SectionTitle>{t('catalog.index.search.groups')}</SectionTitle>
            <ol className="flex flex-col gap-3">
              {res.groups.map((g, i) => (
                <Group key={g.versionId} group={g} index={i} onOpen={() => openReport(g.versionId, 'files')} />
              ))}
            </ol>
          </section>
        </>
      )}
    </div>
  );
}

function Group({ group: g, index, onOpen }: { group: SearchGroupDto; index: number; onOpen: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  return (
    <motion.li
      className="overflow-hidden rounded-md border border-border-1"
      data-search-group={g.versionId}
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(index, stagger.listMax) * stagger.list }}
    >
      <div className="flex items-center gap-3 border-b border-border-1 bg-bg-2 px-3 py-2">
        <span className="num text-xs font-medium text-fg-1">{formatDateTime(g.createdAt, locale)}</span>
        <span className="min-w-0 truncate text-xs text-fg-2">
          {g.planName} <span className="text-fg-3">· {g.serverName}</span>
        </span>
        <span className="ml-auto text-[11px] text-fg-3">{t('catalog.index.search.matches', { count: g.matches.length })}</span>
        <IconButton size="sm" label={t('catalog.index.search.openReport')} icon={<FileText size={13} />} onClick={onOpen} />
      </div>
      <ul>
        {g.matches.map((m) => (
          <li key={m.path} className="grid grid-cols-[minmax(0,1fr)_80px_96px_116px_112px_92px] items-center gap-3 border-b border-border-1/60 px-3 py-1.5 last:border-b-0">
            <span className="num truncate text-xs text-fg-1" title={m.path}>
              {m.path}
            </span>
            <span className="num text-right text-[11px] text-fg-2">{formatBytes(m.size, locale)}</span>
            <HashChip sha={m.sha256} label={t('catalog.index.files.copySha', { name: m.path })} />
            <span className="num truncate text-[11px] text-fg-3">{m.mtime ? formatDateTime(m.mtime, locale) : '—'}</span>
            <FileStatusBadge status={m.status} compact />
            <span
              className={cx('inline-flex items-center gap-1 text-[11px] font-medium', m.changed ? 'text-info' : 'text-fg-3')}
              data-match-changed={m.changed}
            >
              {m.changed ? <FileDiff size={12} aria-hidden /> : <Equal size={12} aria-hidden />}
              {m.changed ? t('catalog.index.search.changed') : t('catalog.index.search.same')}
            </span>
          </li>
        ))}
      </ul>
    </motion.li>
  );
}
