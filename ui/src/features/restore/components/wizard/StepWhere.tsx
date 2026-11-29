/**
 * Step 3 — "Dónde": one card per item.
 * - Database: replace it or create a new one (proposed `shop_restaurada_20261126`), on this or
 *   another server of the same engine, with every table or only some (explorer).
 * - Files: back to the server at the original path, at another path or to a folder of this
 *   Mac; a lazy tree of the version to pick folders and files; the conflict policy with the
 *   count of files that already exist (`PreviewRestore`).
 */
import { RestoreSpaceNote } from '@/features/alerts/space/RestoreSpaceNote';
import { CircleAlert, CircleCheck, Database, Folder, FolderInput, HardDrive, Info, LoaderCircle, Plus, RefreshCcw, Server } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useId, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { IdentityTones } from '@/design-system/identity';
import { quick, reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { Field, INPUT_CLASS, Segmented, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { RestoreItemPreviewDto, RestoreLaneDto, RestoreVersionPointDto, ServerDto } from '@/lib/contracts';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { problemKeyPath } from '../../i18n';
import { isSqliteLane, originalRoot, targetDatabase, type DbTargetDraft, type FilesTargetDraft, type FilesWhere, type TargetDraft } from '../../model/draft';
import { formatMoment } from '../../model/format';
import { isValidDbName, isValidSqlitePath } from '../../model/naming';
import { isAbsolutePath } from '../../model/validation';
import { FileTree } from './FileTree';
import { StepTitle } from './RestoreStepper';
import { TableExplorer } from './TableExplorer';

export interface WhereItem {
  lane: RestoreLaneDto;
  version: RestoreVersionPointDto;
  target: TargetDraft;
  preview: RestoreItemPreviewDto | undefined;
}

export function StepWhere({
  items,
  server,
  servers,
  tones,
  checking,
  showIssues,
  onTarget,
}: {
  items: readonly WhereItem[];
  /** The server of the versions. */
  server: ServerDto;
  servers: readonly ServerDto[];
  tones: IdentityTones;
  checking: boolean;
  showIssues: boolean;
  onTarget: (planId: string, target: TargetDraft) => void;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  return (
    <div>
      <StepTitle title={t('restore.wizard.where.title')} body={t('restore.wizard.where.body')} />
      <div className="flex flex-col gap-4">
        {items.map((item, i) => (
          <motion.section
            key={item.lane.planId}
            initial={{ opacity: 0, y: reduced ? 0 : 8 }}
            animate={{ opacity: 1, y: 0 }}
            transition={reduced ? reducedPreset : { ...smooth, delay: i * stagger.nodes * 2 }}
            className="rounded-lg border border-border-1 bg-bg-2/70 shadow-node"
            aria-label={item.lane.title}
          >
            <CardHeader item={item} tones={tones} checking={checking} />
            <div className="flex flex-col gap-5 px-5 pt-1 pb-5">
              {item.target.kind === 'database' ? (
                <DbTarget item={item} target={item.target} server={server} servers={servers} showIssues={showIssues} onChange={(target) => onTarget(item.lane.planId, target)} />
              ) : (
                <FilesTarget item={item} target={item.target} server={server} showIssues={showIssues} onChange={(target) => onTarget(item.lane.planId, target)} />
              )}
              <RestoreSpaceNote preview={item.preview} />
            </div>
          </motion.section>
        ))}
      </div>
    </div>
  );
}

function CardHeader({ item, tones, checking }: { item: WhereItem; tones: IdentityTones; checking: boolean }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const db = item.lane.kind === 'database';
  const Icon = db ? Database : Folder;
  const p = item.preview;
  const what = db ? t('restore.wizard.where.tables', { count: p?.writes ?? 0, n: formatNumber(p?.writes ?? 0, locale) }) : t('restore.wizard.where.files.files', { count: p?.writes ?? 0, n: formatNumber(p?.writes ?? 0, locale) });
  return (
    <header className="flex items-center gap-3 px-5 py-4">
      <span className="grid size-9 shrink-0 place-items-center rounded-full" style={{ background: tones.tint, color: tones.base, boxShadow: `inset 0 0 0 1px ${tones.halo}` }}>
        <Icon size={16} aria-hidden />
      </span>
      <div className="min-w-0 flex-1">
        <h3 className={cx('truncate font-semibold text-fg-1', db ? 'text-md' : 'num text-[13.5px]')}>{item.lane.title}</h3>
        <p className="num text-xs text-fg-3">{t('restore.wizard.where.from', { date: formatMoment(item.version.createdAt, locale) })}</p>
      </div>
      <AnimatePresence mode="wait" initial={false}>
        <motion.span
          key={checking ? 'checking' : p?.problemKey ? 'problem' : 'ok'}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={quick}
          className="flex max-w-[50%] items-center gap-1.5 text-right text-xs"
          role="status"
        >
          {checking || !p ? (
            <>
              <LoaderCircle size={13} className="loop-spin shrink-0 text-fg-3" aria-hidden />
              <span className="text-fg-2">{t('restore.wizard.where.checking')}</span>
            </>
          ) : p.problemKey ? (
            <>
              <CircleAlert size={13} className="shrink-0 text-err" aria-hidden />
              <span className="text-err" title={p.problemDetails}>
                {t(problemKeyPath(p.problemKey))}
              </span>
            </>
          ) : (
            <>
              <CircleCheck size={13} className="shrink-0 text-ok" aria-hidden />
              <span className="num text-fg-2">{t('restore.wizard.where.writes', { what, size: formatBytes(p.bytes, locale) })}</span>
            </>
          )}
        </motion.span>
      </AnimatePresence>
    </header>
  );
}

/** A big radio option: icon, title and one line. */
function OptionTile({
  checked,
  onSelect,
  icon,
  title,
  hint,
  mono = false,
  danger = false,
}: {
  checked: boolean;
  onSelect: () => void;
  icon: ReactNode;
  title: string;
  hint: string;
  mono?: boolean;
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={checked}
      onClick={onSelect}
      className={cx(
        'flex min-w-0 flex-1 items-start gap-3 rounded-md border px-3.5 py-3 text-left transition-[border-color,background-color] duration-150',
        checked ? (danger ? 'border-err/55 bg-tint-err' : 'border-accent/60 bg-tint-ok') : 'border-border-1 bg-bg-1/60 hover:border-border-2',
      )}
    >
      <span className={cx('mt-0.5 grid size-4 shrink-0 place-items-center rounded-full border', checked ? (danger ? 'border-err' : 'border-accent') : 'border-border-2')}>
        {checked && <span className={cx('size-2 rounded-full', danger ? 'bg-err' : 'bg-accent')} />}
      </span>
      <span className="flex min-w-0 flex-col gap-0.5">
        <span className="flex items-center gap-1.5 text-sm font-medium text-fg-1 [&_svg]:shrink-0 [&_svg]:text-fg-3">
          {icon}
          <span className="truncate">{title}</span>
        </span>
        <span className={cx('truncate text-xs text-fg-3', mono && 'num')}>{hint}</span>
      </span>
    </button>
  );
}

function DbTarget({
  item,
  target,
  server,
  servers,
  showIssues,
  onChange,
}: {
  item: WhereItem;
  target: DbTargetDraft;
  server: ServerDto;
  servers: readonly ServerDto[];
  showIssues: boolean;
  onChange: (t: DbTargetDraft) => void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const lane = item.lane;
  const candidates = servers.filter((s) => s.accesses.includes(lane.access));
  const targetServer = servers.find((s) => s.id === target.serverId) ?? server;
  const database = targetDatabase(lane, target);
  // A SQLite file (ADR-007): a new file is a path, not a database name.
  const sqlite = isSqliteLane(lane);
  const p = item.preview;
  if (lane.access === 'redis') return <RedisGuided />;
  const nameError =
    target.mode === 'createNew' && (showIssues || target.nameTouched) && !(sqlite ? isValidSqlitePath(target.newName) : isValidDbName(target.newName))
      ? t('restore.wizard.issues.dbName')
      : target.mode === 'createNew' && p?.databaseExists === true
        ? t('restore.wizard.issues.dbExists')
        : null;

  return (
    <>
      <div role="radiogroup" aria-label={t('restore.wizard.steps.where')} className="flex gap-3">
        <OptionTile
          checked={target.mode === 'replaceExisting'}
          onSelect={() => onChange({ ...target, mode: 'replaceExisting' })}
          icon={<RefreshCcw size={14} aria-hidden />}
          title={t('restore.wizard.where.db.replace', { db: lane.title })}
          hint={sqlite ? t('restore.wizard.where.db.sqliteReplaceHint', { server: targetServer.name }) : t('restore.wizard.where.db.replaceHint', { server: targetServer.name })}
          danger
        />
        <OptionTile
          checked={target.mode === 'createNew'}
          onSelect={() => onChange({ ...target, mode: 'createNew' })}
          icon={<Plus size={14} aria-hidden />}
          title={sqlite ? t('restore.wizard.where.db.sqliteCreateNew') : t('restore.wizard.where.db.createNew')}
          hint={t('restore.wizard.where.db.createNewHint')}
        />
      </div>
      <div className="grid grid-cols-2 gap-4">
        <Field label={t('restore.wizard.where.db.server')}>
          {({ id: fid }) => (
            <select id={fid} className={INPUT_CLASS} value={target.serverId} onChange={(e) => onChange({ ...target, serverId: e.target.value })}>
              {candidates.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.id === server.id ? t('restore.wizard.where.db.serverOriginal', { name: s.name }) : `${s.name} · ${s.host}`}
                </option>
              ))}
            </select>
          )}
        </Field>
        <AnimatePresence initial={false} mode="popLayout">
          {target.mode === 'createNew' ? (
            <motion.div key="name" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={quick}>
              <Field
                label={sqlite ? t('restore.wizard.where.db.sqliteName') : t('restore.wizard.where.db.name')}
                hint={sqlite ? t('restore.wizard.where.db.sqliteNameHint') : t('restore.wizard.where.db.nameHint')}
                error={nameError}
              >
                {({ id: fid, describedBy, invalid }) => (
                  <TextInput
                    id={fid}
                    mono
                    spellCheck={false}
                    autoComplete="off"
                    aria-describedby={describedBy}
                    aria-invalid={invalid || undefined}
                    value={target.newName}
                    onChange={(e) => onChange({ ...target, newName: e.target.value, nameTouched: true })}
                  />
                )}
              </Field>
            </motion.div>
          ) : (
            <motion.div key="exists" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={quick} className="flex items-end pb-2">
              {p?.databaseExists !== undefined && (
                <p className={cx('flex items-center gap-1.5 text-xs', p.databaseExists ? 'text-fg-2' : 'text-err')}>
                  {p.databaseExists ? <CircleCheck size={13} className="text-ok" aria-hidden /> : <CircleAlert size={13} aria-hidden />}
                  {p.databaseExists
                    ? t('restore.wizard.where.db.exists', { db: database, server: targetServer.name })
                    : t('restore.wizard.where.db.missing', { db: database, server: targetServer.name })}
                </p>
              )}
            </motion.div>
          )}
        </AnimatePresence>
      </div>
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-3">
          <span id={`${id}-tables`} className="text-xs font-medium text-fg-2">
            {t('restore.wizard.where.db.tables')}
          </span>
          <Segmented
            size="sm"
            label={t('restore.wizard.where.db.tables')}
            value={target.allTables ? 'all' : 'some'}
            onChange={(v) => onChange({ ...target, allTables: v === 'all' })}
            options={[
              { value: 'all', label: t('restore.wizard.where.db.allTables') },
              { value: 'some', label: t('restore.wizard.where.db.someTables') },
            ]}
          />
        </div>
        <AnimatePresence initial={false}>
          {!target.allTables && (
            <motion.div initial={{ opacity: 0, height: 0 }} animate={{ opacity: 1, height: 'auto' }} exit={{ opacity: 0, height: 0 }} transition={smooth} className="overflow-hidden">
              <TableExplorer versionId={item.version.id} selected={target.tables} onChange={(tables) => onChange({ ...target, tables })} />
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </>
  );
}

/** Redis (RF-57): the RDB is uploaded next to the live one; the user replaces it. */
function RedisGuided() {
  const { t: ts } = useTranslation('sources');
  return (
    <div className="flex items-start gap-3 rounded-md border border-border-1 bg-tint-info px-4 py-3" data-testid="redis-guided" role="note">
      <Info size={16} className="mt-0.5 shrink-0 text-info" aria-hidden />
      <div>
        <p className="text-sm font-semibold text-fg-1">{ts('restore.redisGuidedTitle')}</p>
        <p className="mt-1 max-w-[70ch] text-xs leading-relaxed text-fg-2">{ts('restore.redisGuided')}</p>
        <p className="mt-1 max-w-[70ch] text-xs leading-relaxed text-fg-3">{ts('restore.redisNeedsSsh')}</p>
      </div>
    </div>
  );
}

function FilesTarget({
  item,
  target,
  server,
  showIssues,
  onChange,
}: {
  item: WhereItem;
  target: FilesTargetDraft;
  server: ServerDto;
  showIssues: boolean;
  onChange: (t: FilesTargetDraft) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [samples, setSamples] = useState(false);
  const lane = item.lane;
  const p = item.preview;
  const set = (where: FilesWhere) => onChange({ ...target, where });
  const pathValue = target.where === 'otherPath' ? target.otherPath : target.localPath;
  const pathTouched = pathValue.length > 0 || showIssues;
  const pathError = target.where !== 'original' && pathTouched && !isAbsolutePath(pathValue) ? t('restore.wizard.issues.path') : null;

  return (
    <>
      <div role="radiogroup" aria-label={t('restore.wizard.steps.where')} className="flex gap-3">
        <OptionTile
          checked={target.where === 'original'}
          onSelect={() => set('original')}
          icon={<Server size={14} aria-hidden />}
          title={t('restore.wizard.where.files.original')}
          hint={t('restore.wizard.where.files.originalHint', { server: server.name, path: originalRoot(lane) })}
          mono
        />
        <OptionTile
          checked={target.where === 'otherPath'}
          onSelect={() => set('otherPath')}
          icon={<FolderInput size={14} aria-hidden />}
          title={t('restore.wizard.where.files.otherPath')}
          hint={t('restore.wizard.where.files.otherPathHint', { server: server.name })}
        />
        <OptionTile
          checked={target.where === 'local'}
          onSelect={() => set('local')}
          icon={<HardDrive size={14} aria-hidden />}
          title={t('restore.wizard.where.files.local')}
          hint={t('restore.wizard.where.files.localHint')}
        />
      </div>
      <AnimatePresence initial={false} mode="wait">
        {target.where !== 'original' && (
          <motion.div key={target.where} initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }} transition={quick}>
            <Field
              label={target.where === 'local' ? t('restore.wizard.where.files.localPath') : t('restore.wizard.where.files.path', { server: server.name })}
              hint={target.where === 'local' ? t('restore.wizard.where.files.localPathHint') : undefined}
              error={pathError}
            >
              {({ id, describedBy, invalid }) => (
                <TextInput
                  id={id}
                  mono
                  spellCheck={false}
                  autoComplete="off"
                  placeholder={target.where === 'local' ? '/Users/…/Restaurado' : `${lane.title}-restaurado`}
                  aria-describedby={describedBy}
                  aria-invalid={invalid || undefined}
                  value={pathValue}
                  onChange={(e) => onChange(target.where === 'local' ? { ...target, localPath: e.target.value } : { ...target, otherPath: e.target.value })}
                />
              )}
            </Field>
          </motion.div>
        )}
      </AnimatePresence>
      <div className="flex flex-col gap-2">
        <span className="text-xs font-medium text-fg-2">{t('restore.wizard.where.files.contents')}</span>
        <FileTree versionId={item.version.id} selection={target.selection} onChange={(selection) => onChange({ ...target, selection })} />
      </div>
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-3">
          <span className="text-xs font-medium text-fg-2">{t('restore.wizard.where.files.conflicts')}</span>
          <Segmented
            size="sm"
            label={t('restore.wizard.where.files.conflicts')}
            value={target.conflict}
            onChange={(conflict) => onChange({ ...target, conflict })}
            options={(['skip', 'overwrite', 'keepBoth'] as const).map((c) => ({ value: c, label: t(`restore.conflict.${c}`) }))}
          />
        </div>
        <div className="flex items-start justify-between gap-4 rounded-md border border-border-1 bg-bg-1/60 px-3.5 py-2.5 text-xs">
          <span className="flex flex-col gap-0.5">
            <span className={cx('num font-medium', p && p.conflicts > 0 ? (target.conflict === 'overwrite' ? 'text-warn' : 'text-fg-1') : 'text-fg-2')}>
              {p ? (p.conflicts > 0 ? t('restore.wizard.where.files.conflictCount', { count: p.conflicts, n: formatNumber(p.conflicts, locale) }) : t('restore.wizard.where.files.noConflicts')) : t('restore.wizard.where.checking')}
            </span>
            <span className="text-fg-3">{t(`restore.conflict.${target.conflict}Hint`)}</span>
          </span>
          {p && p.conflictSamples.length > 0 && (
            <button type="button" onClick={() => setSamples((s) => !s)} className="shrink-0 font-medium text-info hover:underline">
              {samples ? t('restore.wizard.where.files.hideSamples') : t('restore.wizard.where.files.showSamples')}
            </button>
          )}
        </div>
        <AnimatePresence initial={false}>
          {samples && p && (
            <motion.ul
              initial={{ opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: 'auto' }}
              exit={{ opacity: 0, height: 0 }}
              transition={smooth}
              className="num max-h-36 overflow-y-auto rounded-md border border-border-1 bg-bg-0/50 px-3.5 py-2 text-[11.5px] text-fg-2"
            >
              {p.conflictSamples.map((s) => (
                <li key={s} className="truncate leading-6">
                  {s}
                </li>
              ))}
              {p.conflicts > p.conflictSamples.length && <li className="leading-6 text-fg-3">+ {formatNumber(p.conflicts - p.conflictSamples.length, locale)}</li>}
            </motion.ul>
          )}
        </AnimatePresence>
      </div>
    </>
  );
}
