/**
 * The live checks of an `.arkaignore` (SDD §6.3.2), under its editor: the invalid rules with
 * their line (they are skipped, never fatal), the rules that exclude everything, a file
 * outside the root of the task (it would not apply) and one that is too large. State is never
 * colour only: every line carries an icon and its text.
 */
import { CircleAlert, CircleCheck, TriangleAlert } from 'lucide-react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { fileWarnings, parseIgnore } from '@/lib/ignore';

export function IgnoreChecks({ text, dir, root }: { text: string; dir: string; root?: string }) {
  const { t } = useTranslation('files');
  const { rules, issues } = useMemo(() => parseIgnore(text), [text]);
  const warnings = useMemo(() => fileWarnings(text, dir, root), [text, dir, root]);
  const isRoot = root !== undefined && root.replace(/\/+$/, '') === dir.replace(/\/+$/, '');
  return (
    <div className="flex flex-col gap-1 text-xs" aria-live="polite" data-testid="ignore-checks">
      {issues.length === 0 ? (
        <p className="flex items-center gap-1.5 text-fg-2">
          <CircleCheck size={13} aria-hidden className="shrink-0 text-ok" />
          {t('ignore.ok')} · {t('ignore.rules', { count: rules.length })}
        </p>
      ) : (
        <>
          <ul className="flex flex-col gap-0.5" aria-label={t('ignore.invalidNote')}>
            {issues.map((issue) => (
              <li key={issue.line} className="flex items-center gap-1.5 text-fg-1" data-testid="ignore-issue">
                <CircleAlert size={13} aria-hidden className="shrink-0 text-err" />
                {t('ignore.issue.title', { line: issue.line, reason: t(`ignore.issue.${issue.code}`) })}
              </li>
            ))}
          </ul>
          <p className="text-fg-3">{t('ignore.invalidNote')}</p>
        </>
      )}
      {warnings.catchAll.length > 0 && (
        <p className="flex items-start gap-1.5 text-fg-1" data-testid="ignore-catchall">
          <TriangleAlert size={13} aria-hidden className="mt-px shrink-0 text-warn" />
          <span>
            {t('ignore.catchAll', { count: warnings.catchAll.length, lines: warnings.catchAll.join(', ') })}
            {isRoot && ` ${t('ignore.catchAllRoot')}`}
          </span>
        </p>
      )}
      {warnings.outsideRoot && root && (
        <p className="flex items-start gap-1.5 text-fg-1" data-testid="ignore-outside">
          <TriangleAlert size={13} aria-hidden className="mt-px shrink-0 text-warn" />
          {t('ignore.outsideRoot', { root })}
        </p>
      )}
      {warnings.tooLarge && (
        <p className="flex items-start gap-1.5 text-fg-1">
          <TriangleAlert size={13} aria-hidden className="mt-px shrink-0 text-warn" />
          {t('ignore.tooLarge')}
        </p>
      )}
    </div>
  );
}
