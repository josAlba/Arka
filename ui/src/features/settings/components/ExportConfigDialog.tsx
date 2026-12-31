/**
 * "Exportar la configuración…" (SDD §9.5): a selection tree groups → servers →
 * tasks (+ the settings), what to do with the passwords, and the save dialog of the
 * system (the backend asks where).
 */
import { FileUp, Folder, HardDrive, KeyRound, ListChecks, Server } from 'lucide-react';
import { useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Checkbox, Dialog, Field, Segmented, Skeleton, TextInput } from '@/design-system/primitives';
import { errorText } from '@/lib/errors';
import { useDestinations } from '@/lib/ipc-destinations';
import { usePlans, useServerGroups, useServers } from '@/lib/ipc';
import { StrengthMeter } from '@/features/destinations/components/StrengthMeter';
import { useExportConfig } from '@/lib/ipc-ops';
import { useToasts } from '@/shell/toasts';
import {
  buildDestinations,
  buildTree,
  closure,
  destinationState,
  groupState,
  isDestinationForced,
  isEmpty,
  passwordIssue,
  preselect,
  selectAll,
  selectNone,
  serverState,
  toggleDestination,
  toggleGroup,
  togglePlan,
  toggleServer,
  toRequest,
  type Selection,
  type TreeDestination,
  type TreeGroup,
} from '../model/config';
import { useOpsDialogs, type ExportPreselection } from '../store/opsDialogs';

export function ExportConfigDialog() {
  const { t } = useTranslation();
  const exportWith = useOpsDialogs((s) => s.exportWith);
  const close = useOpsDialogs((s) => s.close);
  const open = exportWith !== undefined;
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && close()}
      size="lg"
      icon={<FileUp size={17} />}
      title={t('ops.config.exportTitle')}
      description={t('ops.config.exportDescription')}
    >
      {open && <ExportBody preselection={exportWith} onDone={close} />}
    </Dialog>
  );
}

function ExportBody({ preselection, onDone }: { preselection: ExportPreselection | null; onDone: () => void }) {
  const { t } = useTranslation();
  const groups = useServerGroups();
  const servers = useServers();
  const plans = usePlans();
  const destinations = useDestinations();
  const tree = useMemo(
    () => (groups.data && servers.data && plans.data ? buildTree(groups.data, servers.data, plans.data, t('groups.ungrouped')) : null),
    [groups.data, servers.data, plans.data, t],
  );
  const dests = useMemo(() => (destinations.data && plans.data ? buildDestinations(destinations.data, plans.data) : null), [destinations.data, plans.data]);
  if (!tree || !dests) {
    return (
      <div className="flex flex-col gap-3">
        <Skeleton className="h-48 rounded-md" />
        <Skeleton className="h-20 rounded-md" />
      </div>
    );
  }
  return <ExportForm tree={tree} dests={dests} preselection={preselection} onDone={onDone} />;
}

function ExportForm({ tree, dests, preselection, onDone }: { tree: TreeGroup[]; dests: TreeDestination[]; preselection: ExportPreselection | null; onDone: () => void }) {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const exportConfig = useExportConfig();
  const [sel, setSel] = useState<Selection>(() => preselect(tree, preselection, dests));
  const [mode, setMode] = useState<'exclude' | 'encrypt'>('exclude');
  const [password, setPassword] = useState('');
  const [repeat, setRepeat] = useState('');
  const [touched, setTouched] = useState(false);
  const counts = closure(sel, tree, dests);
  const issue = mode === 'encrypt' ? passwordIssue(password, repeat) : null;
  const empty = isEmpty(sel, tree, dests);

  const submit = () => {
    setTouched(true);
    if (empty || issue) return;
    exportConfig.mutate(
      { selection: toRequest(sel, tree, dests), secrets: mode === 'encrypt' ? { mode: 'encrypt', password } : { mode: 'exclude' } },
      {
        onSuccess: (result) => {
          if (result.path === null) {
            toast({ tone: 'neutral', text: t('ops.config.cancelled') });
            return;
          }
          toast({ tone: 'ok', text: t('ops.config.saved', { path: result.path }) });
          onDone();
        },
        onError: (e) => toast({ tone: 'err', text: t('ops.config.exportFailed', { message: errorText(t, e) }) }),
      },
    );
  };

  return (
    <div className="flex flex-col gap-5">
      <section aria-label={t('ops.config.tree')} className="flex flex-col gap-2">
        <div className="flex items-center justify-between">
          <p className="text-xs font-medium text-fg-2">{t('ops.config.tree')}</p>
          <div className="flex gap-1">
            <Button size="sm" variant="ghost" icon={<ListChecks size={13} aria-hidden />} onClick={() => setSel(selectAll(tree, dests))}>
              {t('ops.config.everything')}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setSel(selectNone())}>
              {t('ops.config.nothing')}
            </Button>
          </div>
        </div>
        <ul className="max-h-[34vh] overflow-y-auto overscroll-contain rounded-md border border-border-1 bg-bg-2 py-1" data-testid="export-tree">
          {tree.map((g) => (
            <li key={g.id ?? 'ungrouped'}>
              <TreeRow
                depth={0}
                icon={<Folder size={14} aria-hidden />}
                label={g.name}
                state={groupState(sel, g)}
                onChange={(on) => setSel((s) => toggleGroup(s, g, on))}
              />
              <ul>
                {g.servers.map((s) => (
                  <li key={s.id}>
                    <TreeRow
                      depth={1}
                      icon={<Server size={13} aria-hidden />}
                      label={s.name}
                      meta={s.host}
                      state={serverState(sel, s)}
                      onChange={(on) => setSel((x) => toggleServer(x, g, s, on))}
                    />
                    <ul>
                      {s.tasks.map((task) => (
                        <li key={task.id}>
                          <TreeRow depth={2} label={task.name} state={sel.plans.has(task.id)} onChange={(on) => setSel((x) => togglePlan(x, task.id, on))} />
                        </li>
                      ))}
                    </ul>
                  </li>
                ))}
              </ul>
            </li>
          ))}
          {dests.length > 0 && (
            <li data-testid="export-destinations">
              <TreeRow depth={0} icon={<HardDrive size={14} aria-hidden />} label={t('ops.config.destinations')} state={false} heading />
              {dests.map((d) => {
                const forced = isDestinationForced(sel, d);
                return (
                  <TreeRow
                    key={d.id}
                    depth={1}
                    label={d.name}
                    meta={forced ? t('ops.config.destinationUsed') : undefined}
                    state={destinationState(sel, d)}
                    disabled={forced}
                    onChange={(on) => setSel((x) => toggleDestination(x, d.id, on))}
                  />
                );
              })}
            </li>
          )}
        </ul>
        <label className="flex items-start gap-2.5 px-1 pt-1">
          <Checkbox checked={sel.settings} label={t('ops.config.settings')} onChange={(on) => setSel((s) => ({ ...s, settings: on }))} className="mt-0.5" />
          <span className="flex flex-col">
            <span className="text-sm text-fg-1">{t('ops.config.settings')}</span>
            <span className="text-xs text-fg-3">{t('ops.config.settingsHint')}</span>
          </span>
        </label>
      </section>

      <section className="flex flex-col gap-3">
        <div className="flex items-center justify-between gap-4">
          <p className="flex items-center gap-2 text-xs font-medium text-fg-2">
            <KeyRound size={13} aria-hidden />
            {t('ops.config.secrets')}
          </p>
          <Segmented
            size="sm"
            label={t('ops.config.secrets')}
            value={mode}
            onChange={setMode}
            options={[
              { value: 'exclude', label: t('ops.config.secretsExclude') },
              { value: 'encrypt', label: t('ops.config.secretsEncrypt') },
            ]}
          />
        </div>
        <p className="text-xs leading-relaxed text-fg-3">{mode === 'encrypt' ? t('ops.config.secretsEncryptHint') : t('ops.config.secretsExcludeHint')}</p>
        {mode === 'encrypt' && (
          <div className="grid grid-cols-2 gap-3">
            <div className="flex flex-col gap-2">
              <Field label={t('ops.config.password')} error={touched && issue === 'weak' ? t('ops.config.weak') : null}>
                {({ id, describedBy, invalid }) => (
                  <TextInput id={id} type="password" autoComplete="new-password" aria-describedby={describedBy} aria-invalid={invalid || undefined} value={password} onChange={(e) => setPassword(e.target.value)} />
                )}
              </Field>
              <StrengthMeter password={password} />
            </div>
            <Field label={t('ops.config.repeat')} error={touched && issue === 'mismatch' ? t('ops.config.mismatch') : null}>
              {({ id, describedBy, invalid }) => (
                <TextInput id={id} type="password" autoComplete="new-password" aria-describedby={describedBy} aria-invalid={invalid || undefined} value={repeat} onChange={(e) => setRepeat(e.target.value)} />
              )}
            </Field>
          </div>
        )}
      </section>

      <div className="flex items-center justify-between gap-3 border-t border-border-1 pt-4">
        <p className="tnum text-xs text-fg-2" role="status">
          {empty ? t('ops.config.empty') : t('ops.config.summary', counts)}
        </p>
        <div className="flex gap-2">
          <Button variant="ghost" onClick={onDone}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" icon={<FileUp size={14} aria-hidden />} disabled={empty || exportConfig.isPending || (touched && issue !== null)} onClick={submit}>
            {exportConfig.isPending ? t('ops.config.saving') : t('ops.config.save')}
          </Button>
        </div>
      </div>
    </div>
  );
}

function TreeRow({
  depth,
  icon,
  label,
  meta,
  state,
  disabled,
  heading,
  onChange,
}: {
  depth: 0 | 1 | 2;
  icon?: ReactNode;
  label: string;
  meta?: string;
  state: boolean | 'mixed';
  disabled?: boolean;
  /** A section title: no checkbox. */
  heading?: boolean;
  onChange?: (on: boolean) => void;
}) {
  const pad = depth === 0 ? 'pl-3' : depth === 1 ? 'pl-8' : 'pl-[3.25rem]';
  return (
    <div className={`flex h-8 items-center gap-2.5 pr-3 ${pad} hover:bg-hover`} onClick={() => !disabled && onChange?.(state !== true)}>
      {!heading && <Checkbox checked={state} label={label} disabled={disabled} onChange={(on) => onChange?.(on)} />}
      {icon && <span className="text-fg-3">{icon}</span>}
      <span className={depth === 0 ? 'truncate text-sm font-medium text-fg-1' : 'truncate text-sm text-fg-1'}>{label}</span>
      {meta && <span className="num ml-auto truncate text-xs text-fg-3">{meta}</span>}
    </div>
  );
}
