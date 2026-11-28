/** A folder path that is saved when you leave the field (or press Enter), if valid. */
import { CircleAlert } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { TextInput } from '@/design-system/primitives';
import { validatePath } from '../model/settings';

export function PathField({ id, value, onCommit, describedBy }: { id: string; value: string; onCommit: (v: string) => void; describedBy?: string }) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState(value);
  const [base, setBase] = useState(value);
  // Last value sent: Enter followed by blur (before the stored value is refetched) is one change.
  const [committed, setCommitted] = useState(value);
  if (value !== base) {
    // The stored value changed elsewhere: follow it.
    setBase(value);
    setDraft(value);
    setCommitted(value);
  }
  const issue = validatePath(draft);
  const commit = () => {
    const next = draft.trim();
    if (issue || next === committed) return;
    setCommitted(next);
    onCommit(next);
  };
  const errorId = `${id}-error`;
  return (
    <div className="flex flex-col gap-1.5">
      <TextInput
        id={id}
        mono
        spellCheck={false}
        value={draft}
        aria-invalid={issue ? true : undefined}
        aria-describedby={[describedBy, issue ? errorId : null].filter(Boolean).join(' ') || undefined}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === 'Enter') commit();
          if (e.key === 'Escape') setDraft(value);
        }}
      />
      {issue && (
        <p id={errorId} className="flex items-center gap-1.5 text-xs text-err">
          <CircleAlert size={12} aria-hidden />
          {t(issue === 'required' ? 'settings.errors.pathRequired' : 'settings.errors.pathRelative')}
        </p>
      )}
    </div>
  );
}
