/**
 * Step 4 — "Seguridad": the switch "Hacer una copia del estado actual antes de restaurar" (on by
 * default, explained: it is what makes "Deshacer" possible) and, for every database that will be
 * replaced, a field where its name has to be typed; for every folder of the server whose files
 * will be overwritten, the same with its path and the number of files that already exist there
 * (the final button waits until they match).
 */
import { Check, Database, Folder, ShieldCheck, ShieldOff, TriangleAlert } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Switch } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ServerDto } from '@/lib/contracts';
import { confirmNameOf, overwriteConfirmOf } from '../../model/draft';
import { StepTitle } from './RestoreStepper';
import type { WhereItem } from './StepWhere';

export function StepSafety({
  items,
  serverId,
  servers,
  safetyBackup,
  confirm,
  showIssues,
  onSafety,
  onConfirm,
}: {
  items: readonly WhereItem[];
  /** The server of the restore (where the files of the server are written). */
  serverId: string | null;
  servers: readonly ServerDto[];
  safetyBackup: boolean;
  confirm: Readonly<Record<string, string>>;
  showIssues: boolean;
  onSafety: (on: boolean) => void;
  onConfirm: (planId: string, text: string) => void;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  // What the safety backup copies: the resources (with a task) that are replaced or overwritten.
  const copied = items.filter((i) => i.preview?.destructive && i.preview.safetyPlanId);
  const destructive = items.filter((i) => i.preview?.destructive ?? (i.target.kind === 'database' ? i.target.mode === 'replaceExisting' : i.target.conflict === 'overwrite'));
  const needed = destructive.length > 0;
  const replaced = items.filter((i) => i.target.kind === 'database' && i.target.mode === 'replaceExisting');
  const overwritten = items.filter((i) => overwriteConfirmOf(i.lane, i.target) !== undefined);
  const serverName = (id: string | null | undefined) => servers.find((s) => s.id === id)?.name ?? '';
  const on = safetyBackup && needed;
  const what = copied.map((i) => i.lane.title).join(' + ') || destructive.map((i) => i.lane.title).join(' + ');

  return (
    <div>
      <StepTitle title={t('restore.wizard.safety.title')} body={t('restore.wizard.safety.body')} />
      <section
        className={cx(
          'relative overflow-hidden rounded-lg border px-5 py-5 transition-colors duration-300',
          on ? 'border-accent/45 bg-tint-ok' : needed ? 'border-warn/40 bg-tint-warn' : 'border-border-1 bg-bg-2/70',
        )}
      >
        <div className="flex items-start gap-4">
          <span className={cx('grid size-12 shrink-0 place-items-center rounded-full transition-colors duration-300', on ? 'bg-accent text-accent-fg' : 'bg-hover text-fg-2')}>
            <AnimatePresence mode="wait" initial={false}>
              <motion.span
                key={on ? 'on' : 'off'}
                initial={{ scale: reduced ? 1 : 0.6, opacity: 0 }}
                animate={{ scale: 1, opacity: 1 }}
                exit={{ scale: reduced ? 1 : 0.6, opacity: 0 }}
                transition={reduced ? reducedPreset : spring.snappy}
                className="grid place-items-center"
              >
                {on ? <ShieldCheck size={22} aria-hidden /> : <ShieldOff size={22} aria-hidden />}
              </motion.span>
            </AnimatePresence>
          </span>
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-4">
              <h3 id="safety-label" className="text-md font-semibold text-fg-1">
                {t('restore.wizard.safety.backup')}
              </h3>
              <Switch checked={on} onCheckedChange={onSafety} disabled={!needed} label={t('restore.wizard.safety.backup')} />
            </div>
            <p className="mt-1.5 max-w-[70ch] text-sm leading-relaxed text-fg-2">
              {!needed ? t('restore.wizard.safety.backupNotNeeded') : on ? t('restore.wizard.safety.backupOn', { what }) : t('restore.wizard.safety.backupOff')}
            </p>
            {on && copied.length > 0 && (
              <ul className="mt-3 flex flex-wrap gap-2" aria-label={t('restore.wizard.safety.backupTasks')}>
                {copied.map((i) => (
                  <li key={i.lane.planId} className="inline-flex h-7 items-center gap-1.5 rounded-full border border-accent/30 bg-bg-1/70 px-2.5 text-xs text-fg-1">
                    {i.lane.kind === 'database' ? <Database size={12} className="text-ok" aria-hidden /> : <Folder size={12} className="text-ok" aria-hidden />}
                    <span className={i.lane.kind === 'files' ? 'num' : undefined}>{i.lane.planName}</span>
                  </li>
                ))}
              </ul>
            )}
            {on && needed && copied.length === 0 && <p className="mt-2 text-xs text-fg-3">{t('restore.wizard.safety.noTask')}</p>}
          </div>
        </div>
      </section>

      <section className="mt-6">
        <h3 className="mb-3 text-sm font-semibold text-fg-1">{t('restore.wizard.safety.confirmTitle')}</h3>
        {replaced.length === 0 && overwritten.length === 0 ? (
          <p className="text-sm text-fg-3">{t('restore.wizard.safety.nothingReplaced')}</p>
        ) : (
          <div className="flex flex-col gap-3">
            {replaced.map((i) => {
              const db = confirmNameOf(i.lane);
              return (
                <ConfirmField
                  key={i.lane.planId}
                  expected={db}
                  body={t('restore.wizard.safety.confirmBody', { db, server: serverName(i.target.kind === 'database' ? i.target.serverId : null) })}
                  okText={t('restore.wizard.safety.confirmOk')}
                  value={confirm[i.lane.planId] ?? ''}
                  showIssues={showIssues}
                  onChange={(text) => onConfirm(i.lane.planId, text)}
                />
              );
            })}
            {overwritten.map((i) => {
              const path = overwriteConfirmOf(i.lane, i.target) ?? '';
              const conflicts = i.preview?.conflicts;
              const vars = { path, server: serverName(serverId), count: conflicts ?? 0 };
              return (
                <ConfirmField
                  key={i.lane.planId}
                  expected={path}
                  body={conflicts !== undefined && conflicts > 0 ? t('restore.wizard.safety.confirmFilesConflicts', vars) : t('restore.wizard.safety.confirmFilesBody', vars)}
                  okText={t('restore.wizard.safety.confirmPathOk')}
                  value={confirm[i.lane.planId] ?? ''}
                  showIssues={showIssues}
                  onChange={(text) => onConfirm(i.lane.planId, text)}
                />
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}

function ConfirmField({
  expected: db,
  body,
  okText,
  value,
  showIssues,
  onChange,
}: {
  /** What has to be typed: the name of the database, or the folder whose files are overwritten. */
  expected: string;
  body: string;
  okText: string;
  value: string;
  showIssues: boolean;
  onChange: (text: string) => void;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const ok = value.trim() === db;
  const wrong = !ok && (value.length >= db.length || (showIssues && value.length > 0));
  const missing = showIssues && value.length === 0;
  return (
    <div className={cx('rounded-lg border px-5 py-4 transition-colors duration-200', ok ? 'border-border-1 bg-bg-2/70' : 'border-err/40 bg-tint-err')}>
      <p className="flex items-start gap-2 text-sm text-fg-1">
        <TriangleAlert size={15} className="mt-0.5 shrink-0 text-err" aria-hidden />
        <span>{body}</span>
      </p>
      <label className="mt-3 flex items-center gap-3">
        <span className="sr-only">{t('restore.wizard.safety.confirmLabel', { db })}</span>
        <input
          value={value}
          onChange={(e) => onChange(e.target.value)}
          spellCheck={false}
          autoComplete="off"
          autoCapitalize="off"
          placeholder={db}
          aria-label={t('restore.wizard.safety.confirmLabel', { db })}
          aria-invalid={wrong || missing || undefined}
          className={cx(
            'num h-10 w-80 rounded-sm border bg-bg-0/70 px-3 text-md text-fg-1 outline-none placeholder:text-fg-3/60 focus-visible:ring-2',
            ok ? 'border-accent/70 focus-visible:ring-accent/30' : wrong || missing ? 'border-err/70 focus-visible:ring-err/30' : 'border-border-2 focus-visible:ring-info/30',
          )}
        />
        <AnimatePresence mode="wait" initial={false}>
          {ok ? (
            <motion.span
              key="ok"
              initial={{ opacity: 0, scale: reduced ? 1 : 0.7 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : spring.snappy}
              className="flex items-center gap-1.5 text-xs font-medium text-ok"
            >
              <Check size={14} strokeWidth={2.8} aria-hidden />
              {okText}
            </motion.span>
          ) : wrong ? (
            <motion.span key="wrong" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={quick} className="text-xs text-err">
              {t('restore.wizard.safety.confirmMismatch', { db })}
            </motion.span>
          ) : null}
        </AnimatePresence>
      </label>
    </div>
  );
}
