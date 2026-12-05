/**
 * The end: the accesses the server has now, each one to change or remove, and what to do next
 * ("Añadir otro acceso", "Finalizar", "Crear una tarea de copia").
 */
import { ListPlus, Lock, LockOpen, PencilLine, Plus, ShieldAlert, ShieldCheck, Trash2 } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Button, IconButton, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { ACCESS_ICON } from '../../components/accessIcons';
import { isDatabase, tunnelOn, usesSftpLogin, type AccessForm, type FormAccessKind } from '../../model/form';
import { formTransit } from '../../model/transit';
import { hintKey, securityKey, transitAttr } from '@/lib/transit';
import type { TransitDto } from '@/lib/contracts';
import { accessSummary, type WizardDraft } from '../model/flow';
import { StepTitle } from '../StepTitle';

export interface StepDoneProps {
  draft: WizardDraft;
  onEdit: (kind: FormAccessKind) => void;
  onRemove: (kind: FormAccessKind) => void;
  onAdd: () => void;
  /** "Crear una tarea de copia" (only when the wizard created the server on its own). */
  onCreateTask?: () => void;
}

/** The fingerprint an access trusts, if it has one to trust. */
function pin(a: AccessForm, sftpKey: string | undefined): string | null | undefined {
  if (a.kind === 'sftp' || (a.kind === 'docker' && a.docker.via === 'ssh')) return a.hostKey ?? null;
  if (a.kind === 'ftp' && a.ftpSecurity !== 'plain') return a.hostKey ?? null;
  if (isDatabase(a.kind) && tunnelOn(a.tunnel)) return usesSftpLogin(a.tunnel) ? (sftpKey ?? null) : (a.tunnel.hostKey ?? null);
  // Reached directly with TLS: its certificate (SDD §16).
  if (isDatabase(a.kind) && a.tls !== 'disabled') return a.certificate ?? null;
  return undefined;
}

export function StepDone({ draft, onEdit, onRemove, onAdd, onCreateTask }: StepDoneProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const name = draft.server.name.trim();
  const host = draft.server.host.trim();
  const sftpKey = draft.saved.find((a) => a.kind === 'sftp')?.hostKey;
  const last = draft.saved.length <= 1;
  return (
    <>
      <StepTitle title={t('serverWizard.done.title', { name })} body={draft.saved.length > 0 ? t('serverWizard.done.body') : t('serverWizard.done.empty')} />
      <div className="flex max-w-[680px] flex-col gap-5">
        <ul className="flex flex-col gap-2" data-testid="wizard-accesses" aria-label={t('servers.editor.accesses')}>
          <AnimatePresence initial={false}>
            {draft.saved.map((a, i) => {
              const Icon = ACCESS_ICON[a.kind];
              const kind = t(`serverWizard.kind.choices.${a.kind}`);
              const key = pin(a, sftpKey);
              return (
                <motion.li
                  key={a.kind}
                  layout={!reduced}
                  initial={reduced ? { opacity: 0 } : { opacity: 0, y: 6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0 }}
                  transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(i, stagger.listMax) * stagger.list }}
                  className="flex items-center gap-3 rounded-md border border-border-1 bg-bg-2 px-3.5 py-2.5"
                  aria-label={kind}
                >
                  <span className="grid size-8 shrink-0 place-items-center rounded-sm bg-hover text-fg-2">
                    <Icon size={15} aria-hidden />
                  </span>
                  <div className="min-w-0 flex-1">
                    <p className="text-sm font-semibold text-fg-1">{kind}</p>
                    <p className="num text-xs [overflow-wrap:anywhere] text-fg-3">
                      {accessSummary(a, host, t('serverPanel.thisComputer'), t('serverPanel.viaBastion'))}
                      {isDatabase(a.kind) && tunnelOn(a.tunnel) && ` · ${t('serverWizard.access.viaTunnel', { host: a.tunnel.mode === 'server' ? host : a.tunnel.host.trim() })}`}
                    </p>
                  </div>
                  <TransitLock transit={formTransit(a)} />
                  {key !== undefined && (
                    <span className={key ? 'inline-flex items-center gap-1 text-xs text-ok' : 'inline-flex items-center gap-1 text-xs text-warn'}>
                      {key ? <ShieldCheck size={13} aria-hidden /> : <ShieldAlert size={13} aria-hidden />}
                      {key ? t('serverWizard.done.keyTrusted') : t('serverWizard.done.keyPending')}
                    </span>
                  )}
                  <Button size="sm" variant="ghost" icon={<PencilLine size={13} aria-hidden />} onClick={() => onEdit(a.kind)} aria-label={`${t('serverWizard.done.edit')} ${kind}`}>
                    {t('serverWizard.done.edit')}
                  </Button>
                  {last ? (
                    <Tooltip content={t('serverWizard.done.removeLast')}>
                      <span tabIndex={0}>
                        <IconButton size="sm" label={t('serverWizard.done.removeLabel', { kind })} icon={<Trash2 size={13} />} disabled tooltip={false} />
                      </span>
                    </Tooltip>
                  ) : (
                    <IconButton size="sm" label={t('serverWizard.done.removeLabel', { kind })} icon={<Trash2 size={13} />} onClick={() => onRemove(a.kind)} />
                  )}
                </motion.li>
              );
            })}
          </AnimatePresence>
        </ul>
        <div>
          <Button icon={<Plus size={14} aria-hidden />} onClick={onAdd}>
            {t('serverWizard.addAnother')}
          </Button>
        </div>
        {onCreateTask && draft.saved.length > 0 && (
          <section className="flex items-center gap-4 rounded-lg border border-accent/30 bg-tint-ok px-4 py-3.5" aria-labelledby="wizard-next">
            <div className="min-w-0 flex-1">
              <h3 id="wizard-next" className="text-sm font-semibold text-fg-1">
                {t('serverWizard.done.nextTitle')}
              </h3>
              <p className="text-xs leading-relaxed text-fg-2">{t('serverWizard.done.nextBody')}</p>
            </div>
            <Button icon={<ListPlus size={14} aria-hidden />} onClick={onCreateTask}>
              {t('serverWizard.done.createTask')}
            </Button>
          </section>
        )}
      </div>
    </>
  );
}

/** The three-state transit lock of an access (SDD §14.3), as in the server panel. */
function TransitLock({ transit }: { transit: TransitDto | undefined }) {
  const { t } = useTranslation();
  if (!transit) return null;
  const label = `${t(securityKey(transit))} · ${t(`schematic.transit.channel.${transit.channel}`)}`;
  const hint = hintKey(transit);
  return (
    <Tooltip content={hint === undefined ? label : `${label}. ${t(hint)}`}>
      <span role="img" tabIndex={0} aria-label={label} data-transit={transitAttr(transit)} className="grid size-6 shrink-0 place-items-center rounded-full text-fg-2 outline-none focus-visible:ring-2 focus-visible:ring-accent">
        {transit.security === 'verified' ? (
          <Lock size={13} aria-hidden />
        ) : transit.security === 'unverified' ? (
          <Lock size={13} aria-hidden className="text-warn" />
        ) : (
          <LockOpen size={13} aria-hidden className="text-warn" />
        )}
      </span>
    </Tooltip>
  );
}
