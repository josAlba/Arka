/**
 * Restore screen (SDD §14.9): the wizard (or the job it started, live and then its result) and,
 * below, the history of restores.
 */
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useRestores } from '@/lib/ipc';
import { useRestoreLive } from '@/lib/restore-live';
import { Screen } from '@/shell/Screen';
import { History } from './components/History';
import { JobView } from './components/JobView';
import { RestoreWizard } from './components/wizard/RestoreWizard';
import { useRestoreUi } from './store';

export default function RestoreScreen() {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const request = useRestoreUi((s) => s.request);
  const following = useRestoreUi((s) => s.following);
  const follow = useRestoreUi((s) => s.follow);
  const history = useRestores({});
  const active = useRestoreLive((s) => Object.keys(s.jobs).length);
  const first = history.data?.pages[0];
  const last = first?.items[0];

  return (
    <Screen
      title={t('restore.title')}
      summary={
        first ? (
          first.total === 0 ? (
            <span>{t('restore.summary.none')}</span>
          ) : (
            <>
              <span>
                {t('restore.summary.count', { count: first.total })}
                {last ? ` · ${t('restore.summary.last', { when: formatRelative(last.createdAt, now, locale) })}` : ''}
              </span>
              {active > 0 && <span className="text-info">{t('restore.summary.active', { count: active })}</span>}
            </>
          )
        ) : undefined
      }
    >
      <AnimatePresence mode="wait" initial={false}>
        <motion.div
          key={following ? `job-${following}` : `wizard-${request.seq}`}
          initial={{ opacity: 0, y: reduced ? 0 : 8 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0 }}
          transition={reduced ? reducedPreset : smooth}
        >
          {following ? <JobView restoreId={following} /> : <RestoreWizard request={request} onStarted={(id) => follow(id)} />}
        </motion.div>
      </AnimatePresence>
      <History />
    </Screen>
  );
}
