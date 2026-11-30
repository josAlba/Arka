/**
 * A dialog to edit one bandwidth policy (SDD §10.17): the general limit, a destination or a
 * server (with "Aplicar también a las bases de datos"). Saving an empty policy removes it.
 */
import { Gauge } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog, Switch } from '@/design-system/primitives';
import type { BandwidthPolicyDto } from '@/bindings';
import { useLocale } from '@/lib/hooks';
import { draftOf, normalizePolicy, policyOf, validatePolicy, type PolicyDraft } from '../../model/bandwidth';
import { BandwidthEditor } from './BandwidthEditor';

export interface BandwidthDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  policy: BandwidthPolicyDto | null;
  /** Shown for servers. */
  applyToDatabases?: boolean;
  pending?: boolean;
  onSave: (policy: BandwidthPolicyDto | null, applyToDatabases: boolean) => void;
}

export function BandwidthDialog({ open, onOpenChange, title, policy, applyToDatabases, pending, onSave }: BandwidthDialogProps) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [draft, setDraft] = useState<PolicyDraft>(() => draftOf(policy, locale));
  const [databases, setDatabases] = useState(applyToDatabases ?? false);
  // Opening again starts from what is saved (adjusted while rendering).
  const [wasOpen, setWasOpen] = useState(open);
  if (wasOpen !== open) {
    setWasOpen(open);
    if (open) {
      setDraft(draftOf(policy, locale));
      setDatabases(applyToDatabases ?? false);
    }
  }
  const dto = policyOf(draft);
  const valid = validatePolicy(dto).length === 0;

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={title}
      icon={<Gauge size={18} />}
      size="md"
      footer={
        <>
          {policy && (
            <Button variant="ghost" className="mr-auto" disabled={pending} onClick={() => onSave(null, false)} data-testid="bandwidth-remove">
              {t('settings.bandwidth.remove')}
            </Button>
          )}
          <Button variant="ghost" onClick={() => onOpenChange(false)}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" disabled={!valid || pending} onClick={() => onSave(normalizePolicy(dto), databases)} data-testid="bandwidth-save">
            {t('settings.bandwidth.save')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5">
        <BandwidthEditor value={draft} onChange={setDraft} />
        {applyToDatabases !== undefined && (
          <div className="flex items-start justify-between gap-4 rounded-sm border border-border-1 p-3">
            <div>
              <p className="text-sm font-medium text-fg-1">{t('settings.bandwidth.applyToDatabases')}</p>
              <p className="mt-0.5 text-xs text-fg-3">{t('settings.bandwidth.applyToDatabasesHint')}</p>
            </div>
            <Switch checked={databases} onCheckedChange={setDatabases} label={t('settings.bandwidth.applyToDatabases')} />
          </div>
        )}
      </div>
    </Dialog>
  );
}
