/**
 * "Espacio libre" in the server editor (SDD §10.9): whether Arka watches the space of the
 * server (off: no connection is ever opened for it) and its own thresholds. Applied at once
 * (`SetSpaceWatch`), like the panel actions; a new server is configured once saved.
 */
import { HardDrive } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Switch } from '@/design-system/primitives';
import { type LowSpacePolicyDto } from '@/lib/contracts-alerts';
import { errorText } from '@/lib/errors';
import { useSetSpaceWatch, useSpaceOverview } from '@/lib/ipc-alerts';
import { useToasts } from '@/shell/toasts';
import { policyValid } from '@/lib/space';
import { PolicyFields } from './PolicyFields';

export function SpaceWatchFields({ serverId }: { serverId: string | null }) {
  const { t } = useTranslation('alerts');
  const { t: tApp } = useTranslation();
  const overview = useSpaceOverview().data;
  const subject = serverId ? overview?.subjects.find((s) => s.kind === 'server' && s.id === serverId) : undefined;
  const set = useSetSpaceWatch();
  const toast = useToasts((s) => s.push);
  const defaults = overview?.defaults;
  const stored = subject?.policy ?? null;
  const [draft, setDraft] = useState<LowSpacePolicyDto | null>(stored);
  const [base, setBase] = useState(stored);
  if (stored !== base) {
    setBase(stored);
    setDraft(stored);
  }
  if (!serverId) {
    return (
      <section aria-labelledby="server-space" className="rounded-lg border border-border-1 p-3.5">
        <h3 id="server-space" className="flex items-center gap-2 text-sm font-semibold text-fg-1">
          <HardDrive size={14} className="text-fg-3" aria-hidden />
          {t('editor.title')}
        </h3>
        <p className="mt-1 text-xs text-fg-3">{t('editor.saveFirst')}</p>
      </section>
    );
  }
  if (!subject || !defaults) return null;
  const apply = (enabled: boolean, policy: LowSpacePolicyDto | null) =>
    set.mutate(
      { subject: { kind: 'server', id: serverId }, enabled, ...(policy ? { policy } : {}) },
      { onError: (e) => toast({ tone: 'err', text: tApp('toast.commandFailed', { message: errorText(tApp, e) }) }) },
    );
  const custom = draft !== null;
  return (
    <section aria-labelledby="server-space" className="flex flex-col gap-3 rounded-lg border border-border-1 p-3.5" data-testid="server-space">
      <h3 id="server-space" className="flex items-center gap-2 text-sm font-semibold text-fg-1">
        <HardDrive size={14} className="text-fg-3" aria-hidden />
        {t('editor.title')}
      </h3>
      <div className="flex items-center justify-between gap-3">
        <div>
          <p className="text-sm text-fg-1">{t('editor.watch')}</p>
          <p className="text-xs text-fg-3">{t('editor.watchHint')}</p>
        </div>
        <Switch checked={subject.enabled} onCheckedChange={(on) => apply(on, draft)} label={t('editor.watch')} />
      </div>
      {subject.enabled && (
        <>
          <div className="flex items-center justify-between gap-3">
            <div>
              <p className="text-sm text-fg-1">{t('editor.custom')}</p>
              <p className="text-xs text-fg-3">{t('editor.customHint', { low: defaults.lowPercent, critical: defaults.criticalPercent })}</p>
            </div>
            <Switch
              checked={custom}
              onCheckedChange={(on) => {
                const next = on ? { ...defaults } : null;
                setDraft(next);
                apply(true, next);
              }}
              label={t('editor.custom')}
            />
          </div>
          {draft && (
            <PolicyFields
              idPrefix={`space-${serverId}`}
              value={draft}
              onChange={(next) => {
                setDraft(next);
                if (policyValid(next)) apply(true, next);
              }}
            />
          )}
        </>
      )}
    </section>
  );
}
