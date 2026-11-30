/** Step 2: "¿Qué quieres configurar?" — one card per access, in groups. Choosing one goes on. */
import { Check, FileBox } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { ACCESS_ICON } from '../../components/accessIcons';
import { CHOICE_GROUPS, choiceState, type WizardChoice, type WizardDraft } from '../model/flow';
import { StepTitle } from '../StepTitle';

const ICONS: Record<WizardChoice, typeof FileBox> = { ...ACCESS_ICON, sqlite: FileBox };

export function StepKind({ draft, onChoose }: { draft: WizardDraft; onChoose: (choice: WizardChoice) => void }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const sqliteVia = draft.saved.some((a) => a.kind === 'sftp') ? 'sftp' : 'local';
  let index = 0;
  return (
    <>
      <StepTitle title={t('serverWizard.kind.title')} body={draft.saved.length > 0 ? t('serverWizard.kind.editBody') : t('serverWizard.kind.body')} />
      <div className="flex flex-col gap-6">
        {CHOICE_GROUPS.map((group) => (
          <section key={group.id} aria-labelledby={`kind-group-${group.id}`}>
            <h3 id={`kind-group-${group.id}`} className="mb-2.5 text-xs font-semibold tracking-wide text-fg-3 uppercase">
              {t(`serverWizard.kind.groups.${group.id}`)}
            </h3>
            <ul className="grid grid-cols-3 gap-3">
              {group.choices.map((choice) => {
                const Icon = ICONS[choice];
                const state = choiceState(draft, choice);
                const delay = Math.min(index++, stagger.listMax) * stagger.list;
                return (
                  <motion.li
                    key={choice}
                    initial={reduced ? { opacity: 0 } : { opacity: 0, y: 6 }}
                    animate={{ opacity: 1, y: 0 }}
                    transition={reduced ? reducedPreset : { ...spring.soft, delay }}
                  >
                    <button
                      type="button"
                      onClick={() => onChoose(choice)}
                      data-choice={choice}
                      className={cx(
                        'group flex h-full w-full flex-col items-start gap-1.5 rounded-md border px-4 py-3.5 text-left transition-colors duration-150',
                        'focus-visible:outline-2 focus-visible:outline-accent',
                        state === 'new' ? 'border-border-2 bg-bg-2 hover:border-fg-3 hover:bg-hover' : 'border-accent/40 bg-tint-ok hover:bg-hover',
                      )}
                    >
                      <span className="flex w-full items-center gap-2 text-sm font-semibold text-fg-1">
                        <span className="grid size-7 place-items-center rounded-sm bg-hover text-fg-2 group-hover:text-fg-1">
                          <Icon size={15} aria-hidden />
                        </span>
                        {t(`serverWizard.kind.choices.${choice}`)}
                      </span>
                      <span className="text-xs leading-relaxed text-fg-3">{t(`serverWizard.kind.hints.${choice}`)}</span>
                      {state !== 'new' && (
                        <span className="mt-auto inline-flex items-center gap-1 pt-1 text-xs font-medium text-ok">
                          <Check size={12} strokeWidth={2.6} aria-hidden />
                          {state === 'configured'
                            ? t('serverWizard.kind.configured')
                            : t('serverWizard.kind.covered', { kind: t(`access.${sqliteVia}`) })}
                        </span>
                      )}
                    </button>
                  </motion.li>
                );
              })}
            </ul>
          </section>
        ))}
      </div>
    </>
  );
}
