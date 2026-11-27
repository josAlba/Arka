/**
 * The dialog of an operation (SDD §6.14, §14.10): the impact computed on the server
 * (`PreviewGitOperation`), and for a destructive one a red frame with what will be lost, the
 * safety copy (on by default: the covering task, else `git stash`) and the name of the branch
 * typed to confirm. Nothing runs until "Ejecutar".
 */
import { AlertTriangle, CircleCheck, ShieldCheck } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog, Field, Switch, TextInput } from '@/design-system/primitives';
import type { GitOperationDto, GitOperationResultDto } from '@/lib/contracts-git';
import { shortId } from '@/lib/contracts-git';
import { BackendError, errorText } from '@/lib/errors';
import { useGitPreview, useRunGitOperation } from '@/lib/ipc-git';
import { operationTarget } from '../model/text';

export function OperationDialog({ repoId, operation, onClose, onDone }: { repoId: string; operation: GitOperationDto; onClose(): void; onDone(result: GitOperationResultDto): void }) {
  const { t } = useTranslation('git');
  const { t: tt } = useTranslation();
  const preview = useGitPreview(repoId, operation);
  const run = useRunGitOperation();
  const [typed, setTyped] = useState('');
  const [safety, setSafety] = useState(true);
  const p = preview.data;
  const destructive = p?.destructive ?? false;
  const word = p?.confirmationWord ?? '';
  const confirmed = !destructive || typed.trim() === word;
  const submit = () => {
    if (!p || !confirmed) return;
    run.mutate(
      { repoId, operation, ...(destructive ? { confirmation: typed.trim() } : {}), safetyBackup: safety },
      { onSuccess: onDone },
    );
  };
  const target = operationTarget(operation);
  const title = t(`dialog.title.${operation.kind}`, { target });
  const lost = p?.impact.lostCommitsTotal ?? 0;
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && !run.isPending && onClose()}
      size="md"
      icon={destructive ? <AlertTriangle size={18} className="text-err" /> : <CircleCheck size={18} />}
      title={title}
      footer={
        <>
          <Button variant="ghost" disabled={run.isPending} onClick={onClose}>
            {t('dialog.cancel')}
          </Button>
          <Button variant={destructive ? 'dangerSolid' : 'primary'} disabled={!p || !confirmed || run.isPending} onClick={submit} data-testid="git-run">
            {run.isPending ? t('dialog.running') : destructive ? t('dialog.runDanger') : t('dialog.run')}
          </Button>
        </>
      }
    >
      <div data-testid="git-operation-dialog" data-destructive={destructive || undefined} className="flex flex-col gap-4 text-sm">
        {preview.isPending && <p className="text-fg-3">{t('dialog.loading')}</p>}
        {preview.isError && <p className="text-err">{errorText(tt, preview.error)}</p>}
        {p && !destructive && (
          <p className="text-fg-2">
            {operation.kind === 'pull' && p.impact.incoming > 0 ? t('dialog.incoming', { count: p.impact.incoming }) : t('dialog.safe')}
          </p>
        )}
        {p && destructive && (
          <div className="flex flex-col gap-3 rounded-md border border-[var(--line-err)] bg-tint-err p-3" role="alert">
            <p className="font-medium text-err">{t('dialog.destructive')}</p>
            {operation.kind === 'checkout' && <p className="text-fg-2">{t('dialog.carried')}</p>}
            <ImpactList title={t('dialog.modified', { count: p.impact.modified.length })} items={p.impact.modified} show={p.impact.modified.length > 0} />
            <ImpactList
              title={t('dialog.lost', { count: lost })}
              items={p.impact.lostCommits.map((c) => `${shortId(c.id)}  ${c.summary}`)}
              show={lost > 0}
              more={lost - p.impact.lostCommits.length}
            />
            <ImpactList title={t('dialog.untracked', { count: p.impact.untracked.length })} items={p.impact.untracked} show={p.impact.untracked.length > 0} muted />
          </div>
        )}
        {p && destructive && (
          <div className="flex items-start gap-3">
            <ShieldCheck size={16} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
            <div className="flex-1">
              <p className="text-fg-1">{t('dialog.safety')}</p>
              <p className="text-xs text-fg-3">
                {safety ? (p.safety.kind === 'backup' ? t('dialog.safetyBackup', { plan: p.safety.planName ?? '' }) : t('dialog.safetyStash')) : t('dialog.safetyOff')}
              </p>
            </div>
            <Switch checked={safety} onCheckedChange={setSafety} label={t('dialog.safety')} />
          </div>
        )}
        {p && destructive && (
          <Field label={t('dialog.confirm', { word })}>
            {({ id, describedBy }) => (
              <TextInput
                id={id}
                aria-describedby={describedBy}
                mono
                autoFocus
                aria-label={t('dialog.confirmLabel')}
                value={typed}
                placeholder={word}
                onChange={(e) => setTyped(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && submit()}
              />
            )}
          </Field>
        )}
        {run.isError && (
          <p className="text-err" role="alert">
            {t('result.failed', { reason: run.error instanceof BackendError && run.error.details ? run.error.details : errorText(tt, run.error) })}
          </p>
        )}
      </div>
    </Dialog>
  );
}

function ImpactList({ title, items, show, more = 0, muted = false }: { title: string; items: string[]; show: boolean; more?: number; muted?: boolean }) {
  if (!show) return null;
  return (
    <div>
      <p className={muted ? 'text-fg-3' : 'text-fg-1'}>{title}</p>
      <ul className="num mt-1 max-h-28 overflow-auto text-xs text-fg-2">
        {items.slice(0, 12).map((i) => (
          <li key={i} className="truncate">
            {i}
          </li>
        ))}
        {(items.length > 12 || more > 0) && <li className="text-fg-3">…</li>}
      </ul>
    </div>
  );
}
