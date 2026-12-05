/**
 * Servidores → Importar desde ~/.ssh/config (SDD §14.4, RF-55): the concrete `Host`s with
 * what already exists, an editable name per host, a group, and the import (one server with an
 * SFTP access by key each). Wildcard hosts are listed as not imported.
 */
import { AlertTriangle, CheckCircle2, FileInput, KeyRound } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, Checkbox, Dialog, Skeleton, TextInput } from '@/design-system/primitives';
import type { SshHostPreviewDto } from '@/lib/contracts-daily';
import { errorText } from '@/lib/errors';
import { useServerGroups } from '@/lib/ipc';
import { useImportSshHosts, useSshImportPreview } from '@/lib/ipc-daily';
import { useToasts } from '@/shell/toasts';

export function SshImportDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation('daily');
  const { t: tt } = useTranslation();
  const preview = useSshImportPreview(open);
  const groups = useServerGroups();
  const run = useImportSshHosts();
  const toast = useToasts((s) => s.push);
  // The user's choices over the defaults (new hosts chosen, suggested names).
  const [picked, setChosen] = useState<Record<string, boolean>>({});
  const [named, setNames] = useState<Record<string, string>>({});
  const [groupId, setGroupId] = useState('');
  const hosts = useMemo(() => preview.data?.hosts ?? [], [preview.data]);

  const chosen = useMemo(() => Object.fromEntries(hosts.map((h) => [h.alias, picked[h.alias] ?? (h.importable && h.status === 'new')])), [hosts, picked]);
  const names = useMemo(() => Object.fromEntries(hosts.map((h) => [h.alias, named[h.alias] ?? h.suggestedName])), [hosts, named]);

  const selected = hosts.filter((h) => chosen[h.alias] && h.importable);
  const submit = () =>
    run.mutate(
      selected.map((h) => ({ alias: h.alias, name: (names[h.alias] ?? h.suggestedName).trim(), ...(groupId ? { groupId } : {}) })),
      {
        onSuccess: (result) => {
          toast({
            tone: result.skipped.length === 0 ? 'ok' : 'warn',
            text: [t('ssh.done', { count: result.created.length }), ...(result.skipped.length > 0 ? [t('ssh.doneSkipped', { count: result.skipped.length })] : [])].join(' · '),
          });
          onOpenChange(false);
        },
        onError: (e) => toast({ tone: 'err', text: errorText(tt, e) }),
      },
    );

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('ssh.title')}
      description={t('ssh.hint')}
      icon={<FileInput size={18} aria-hidden />}
      size="xl"
      footer={
        <>
          <Button variant="ghost" onClick={() => onOpenChange(false)}>
            {tt('common.cancel')}
          </Button>
          <Button variant="primary" disabled={selected.length === 0 || run.isPending} onClick={submit}>
            {t('ssh.import', { count: selected.length })}
          </Button>
        </>
      }
    >
      {preview.isPending ? (
        <div className="flex flex-col gap-2">
          <Skeleton className="h-8" />
          <Skeleton className="h-40" />
        </div>
      ) : preview.data && !preview.data.found ? (
        <p className="py-8 text-center text-sm text-fg-3">{t('ssh.notFound')}</p>
      ) : preview.data ? (
        <div className="flex flex-col gap-3" data-testid="ssh-import">
          <div className="flex flex-wrap items-center justify-between gap-3 text-xs">
            <span className="font-mono text-fg-2">{preview.data.path}</span>
            <Badge tone={preview.data.agentAvailable ? 'ok' : 'neutral'} icon={<KeyRound size={12} aria-hidden />}>
              {t(preview.data.agentAvailable ? 'ssh.agent' : 'ssh.noAgent')}
            </Badge>
          </div>
          <div className="max-h-[52vh] overflow-auto rounded-md border border-border-1">
            <table className="w-full text-sm">
              <thead className="sticky top-0 bg-bg-2 text-left text-xs text-fg-3">
                <tr>
                  <th className="w-10 px-3 py-2" />
                  <th className="px-2 py-2 font-medium">{t('ssh.columns.host')}</th>
                  <th className="px-2 py-2 font-medium">{t('ssh.columns.address')}</th>
                  <th className="px-2 py-2 font-medium">{t('ssh.columns.user')}</th>
                  <th className="px-2 py-2 font-medium">{t('ssh.columns.key')}</th>
                  <th className="px-2 py-2 font-medium">{t('ssh.columns.status')}</th>
                  <th className="px-2 py-2 font-medium">{t('ssh.columns.name')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border-1">
                {hosts.map((h) => (
                  <HostRow
                    key={h.alias}
                    host={h}
                    checked={chosen[h.alias] ?? false}
                    onCheck={(v) => setChosen({ ...picked, [h.alias]: v })}
                    name={names[h.alias] ?? h.suggestedName}
                    onName={(v) => setNames({ ...named, [h.alias]: v })}
                  />
                ))}
              </tbody>
            </table>
          </div>
          {preview.data.skipped.length > 0 && (
            <p className="text-xs text-fg-3">{t('ssh.skipped', { patterns: preview.data.skipped.map((s) => s.pattern).join(', ') })}</p>
          )}
          <label className="flex items-center gap-2 self-start text-xs text-fg-2">
            {t('ssh.group')}
            <select className="h-8 rounded-sm border border-border-2 bg-bg-1 px-2 text-sm text-fg-1" value={groupId} onChange={(e) => setGroupId(e.target.value)}>
              <option value="">{t('ssh.noGroup')}</option>
              {(groups.data ?? []).map((g) => (
                <option key={g.id} value={g.id}>
                  {g.name}
                </option>
              ))}
            </select>
          </label>
        </div>
      ) : null}
    </Dialog>
  );
}

function HostRow({
  host,
  checked,
  onCheck,
  name,
  onName,
}: {
  host: SshHostPreviewDto;
  checked: boolean;
  onCheck: (v: boolean) => void;
  name: string;
  onName: (v: string) => void;
}) {
  const { t } = useTranslation('daily');
  const warning = (w: string) =>
    w === 'proxyJumpUnresolved'
      ? t('ssh.warnings.proxyJumpUnresolved', { via: host.proxyJump ?? '' })
      : w === 'defaultUser'
        ? t('ssh.warnings.defaultUser', { user: host.user ?? '' })
        : w === 'keyMissing'
          ? t('ssh.warnings.keyMissing')
          : t('ssh.warnings.invalid');
  return (
    <tr className={host.importable ? undefined : 'opacity-60'}>
      <td className="px-3 py-2 align-top">
        <Checkbox checked={checked} onChange={onCheck} disabled={!host.importable} label={host.alias} />
      </td>
      <td className="px-2 py-2 align-top">
        <p className="font-medium text-fg-1">{host.alias}</p>
        {host.warnings.map((w) => (
          <p key={w} className="mt-0.5 flex items-start gap-1 text-[11px] text-warn">
            <AlertTriangle size={11} className="mt-0.5 shrink-0" aria-hidden />
            {warning(w)}
          </p>
        ))}
      </td>
      <td className="px-2 py-2 align-top font-mono text-xs text-fg-2">
        {host.host}
        {host.port !== 22 && `:${host.port}`}
        {host.jump && <span className="block text-[11px] text-fg-3">{t('ssh.viaBastion', { host: host.jump.host })}</span>}
      </td>
      <td className="px-2 py-2 align-top text-xs text-fg-2">{host.user ?? '—'}</td>
      <td className="px-2 py-2 align-top font-mono text-[11px] text-fg-3">{host.identityFile ?? '—'}</td>
      <td className="px-2 py-2 align-top whitespace-nowrap">
        <Badge tone={host.status === 'new' ? 'ok' : 'neutral'} icon={host.status === 'new' ? <CheckCircle2 size={11} aria-hidden /> : undefined}>
          {t(`ssh.status.${host.status}`)}
        </Badge>
      </td>
      <td className="px-2 py-2 align-top">
        <TextInput className="h-7 w-40 text-xs" value={name} disabled={!checked} onChange={(e) => onName(e.target.value)} aria-label={`${t('ssh.columns.name')} · ${host.alias}`} />
      </td>
    </tr>
  );
}
