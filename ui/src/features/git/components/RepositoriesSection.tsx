/**
 * "Repositorios" in the server panel of the schematic (SDD §14.10, a slot of `ServerPanel`):
 * the known repositories of the server (with their mode), what its access can do (`git
 * --version`), "Detectar" and "Añadir ruta…". A click opens the Git view.
 */
import { FolderGit2, GitBranch, Lock, Plus, ScanSearch } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Dialog, Field, TextInput, Tooltip } from '@/design-system/primitives';
import { ServerPanelSection, type ServerPanelSlotProps } from '@/features/schematic/components/panel/server/slotKit';
import type { AccessKind } from '@/lib/contracts';
import { errorCode } from '@/lib/errors';
import { useAddGitRepository, useDetectGitRepositories, useGitRepositories, useProbeExecCapability } from '@/lib/ipc-git';
import { useToasts } from '@/shell/toasts';
import { capabilityText } from '../model/text';
import { useGitUi } from '../store';

const GIT_ACCESSES: readonly AccessKind[] = ['sftp', 'local', 'ftp'];

export function RepositoriesSection({ ctx }: ServerPanelSlotProps) {
  const { t } = useTranslation('git');
  const access = GIT_ACCESSES.find((a) => ctx.node.accesses.includes(a)) ?? null;
  const { data } = useGitRepositories(ctx.serverId);
  const detect = useDetectGitRepositories();
  const probe = useProbeExecCapability();
  const push = useToasts((s) => s.push);
  const open = useGitUi((s) => s.open);
  const [adding, setAdding] = useState(false);
  const repos = data?.repositories ?? [];
  if (!access && repos.length === 0) return null;
  const cap = data?.capabilities.find((c) => c.access === access);
  const runDetect = () =>
    detect.mutate(ctx.serverId, {
      onSuccess: (r) => push({ tone: 'ok', text: r.added > 0 ? t('section.detected', { count: r.added }) : t('section.detectedNone') }),
      onError: (e) => push({ tone: 'err', text: errorCode(e) }),
    });
  return (
    <ServerPanelSection
      title={t('section.title')}
      testId="panel-repositories"
      aside={
        <span className="flex items-center gap-1.5 text-[11px] text-fg-3" data-testid="git-capability">
          {capabilityText(t, cap, access)}
          {(access === 'sftp' || access === 'local') && (
            <button type="button" className="text-info hover:underline" disabled={probe.isPending} onClick={() => probe.mutate({ serverId: ctx.serverId, access })}>
              {t('section.capability.probe')}
            </button>
          )}
        </span>
      }
    >
      {repos.length === 0 ? (
        <p className="text-sm text-fg-3">{t('section.empty')}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {repos.map((r) => (
            <li key={r.id}>
              <button
                type="button"
                aria-label={t('section.open', { name: r.name })}
                onClick={() => {
                  ctx.close();
                  open(r.id);
                }}
                className="flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left hover:bg-hover"
              >
                <FolderGit2 size={15} className="shrink-0 text-fg-3" aria-hidden />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm text-fg-1">{r.name}</span>
                  <span className="num block truncate text-[11px] text-fg-3">{r.path}</span>
                </span>
                {r.mode === 'readOnly' ? (
                  <Badge tone="neutral" icon={<Lock size={11} aria-hidden />}>
                    {t('mode.readOnly')}
                  </Badge>
                ) : (
                  <GitBranch size={14} className="text-fg-3" aria-label={t('mode.commands')} />
                )}
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="mt-3 flex gap-2">
        {access ? (
          <>
            <Button size="sm" icon={<ScanSearch size={14} />} disabled={detect.isPending} onClick={runDetect}>
              {detect.isPending ? t('section.detecting') : t('section.detect')}
            </Button>
            <Button size="sm" variant="ghost" icon={<Plus size={14} />} onClick={() => setAdding(true)}>
              {t('section.add')}
            </Button>
          </>
        ) : (
          <Tooltip content={t('section.noAccess')}>
            <span className="text-xs text-fg-3">{t('section.noAccess')}</span>
          </Tooltip>
        )}
      </div>
      {adding && (
        <AddRepositoryDialog
          serverId={ctx.serverId}
          onClose={() => setAdding(false)}
          onAdded={(id) => {
            setAdding(false);
            ctx.close();
            open(id);
          }}
        />
      )}
    </ServerPanelSection>
  );
}

function AddRepositoryDialog({ serverId, onClose, onAdded }: { serverId: string; onClose(): void; onAdded(id: string): void }) {
  const { t } = useTranslation('git');
  const add = useAddGitRepository();
  const [path, setPath] = useState('/var/www/');
  const error = add.error ? (errorCode(add.error) === 'not_found' ? t('add.notFound') : errorCode(add.error)) : undefined;
  const submit = () => add.mutate({ serverId, path }, { onSuccess: onAdded });
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      size="sm"
      icon={<FolderGit2 size={18} />}
      title={t('add.title')}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t('add.cancel')}
          </Button>
          <Button variant="primary" disabled={add.isPending || !path.trim().startsWith('/')} onClick={submit}>
            {t('add.submit')}
          </Button>
        </>
      }
    >
      <Field label={t('add.path')} hint={t('add.hint')} {...(error ? { error } : {})}>
        {({ id, describedBy, invalid }) => (
          <TextInput
            id={id}
            aria-describedby={describedBy}
            aria-invalid={invalid}
            mono
            autoFocus
            value={path}
            onChange={(e) => setPath(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && submit()}
          />
        )}
      </Field>
    </Dialog>
  );
}
