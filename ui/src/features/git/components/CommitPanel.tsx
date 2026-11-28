/** The detail of a commit (SDD §14.10): author, date, full message, parents and files. */
import { Copy, RotateCcw, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, IconButton, Skeleton } from '@/design-system/primitives';
import type { GitChangeKind } from '@/lib/contracts-git';
import { shortId } from '@/lib/contracts-git';
import { formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useGitCommit } from '@/lib/ipc-git';
import { useToasts } from '@/shell/toasts';

const KIND_LETTER: Record<GitChangeKind, string> = { modified: 'M', added: 'A', deleted: 'D', renamed: 'R', copied: 'C', typeChanged: 'T', untracked: '?', conflicted: 'U' };
const KIND_CLASS: Partial<Record<GitChangeKind, string>> = { added: 'text-ok', deleted: 'text-err', conflicted: 'text-warn' };

export function CommitPanel({ repoId, commit, canOperate, onClose, onReset, onSelect }: { repoId: string; commit: string; canOperate: boolean; onClose(): void; onReset(id: string): void; onSelect(id: string): void }) {
  const { t } = useTranslation('git');
  const locale = useLocale();
  const push = useToasts((s) => s.push);
  const { data, isPending } = useGitCommit(repoId, commit);
  return (
    <aside aria-label={t('commit.title')} className="flex w-[360px] shrink-0 flex-col border-l border-border-1 bg-bg-1" data-testid="git-commit-panel">
      <header className="flex items-center gap-2 border-b border-border-1 px-4 py-3">
        <h3 className="flex-1 text-sm font-semibold text-fg-1">
          {t('commit.title')} <span className="num font-normal text-fg-3">{shortId(commit)}</span>
        </h3>
        <IconButton
          size="sm"
          label={t('commit.copy')}
          icon={<Copy size={13} />}
          onClick={() => {
            void navigator.clipboard?.writeText(commit).catch(() => undefined);
            push({ tone: 'info', text: t('commit.copied') });
          }}
        />
        <IconButton size="sm" label={t('commit.close')} icon={<X size={14} />} onClick={onClose} />
      </header>
      {isPending || !data ? (
        <div className="flex flex-col gap-2 p-4">
          <Skeleton className="h-4 w-3/4" />
          <Skeleton className="h-4 w-1/2" />
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-auto p-4 text-sm">
          <p className="whitespace-pre-wrap text-fg-1">{data.message}</p>
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1.5 text-xs">
            <dt className="text-fg-3">{t('commit.author')}</dt>
            <dd className="text-fg-2">
              {data.commit.authorName} <span className="text-fg-3">&lt;{data.commit.authorEmail}&gt;</span>
              <br />
              {formatDateTime(data.commit.authoredAt, locale)}
            </dd>
            {(data.committerName !== data.commit.authorName || data.committedAt !== data.commit.authoredAt) && (
              <>
                <dt className="text-fg-3">{t('commit.committer')}</dt>
                <dd className="text-fg-2">
                  {data.committerName} · {formatDateTime(data.committedAt, locale)}
                </dd>
              </>
            )}
            <dt className="text-fg-3">{t('commit.parents')}</dt>
            <dd className="num flex gap-2">
              {data.commit.parents.map((p) => (
                <button key={p} type="button" className="text-info hover:underline" onClick={() => onSelect(p)}>
                  {shortId(p)}
                </button>
              ))}
            </dd>
          </dl>
          <section>
            <h4 className="mb-1.5 text-xs font-medium text-fg-2">{t('commit.files')}</h4>
            {!data.filesAvailable ? (
              <p className="text-xs text-fg-3">{t('commit.filesReadOnly')}</p>
            ) : data.files.length === 0 ? (
              <p className="text-xs text-fg-3">{t('commit.noFiles')}</p>
            ) : (
              <ul className="flex flex-col gap-1 text-xs">
                {data.files.map((f) => (
                  <li key={f.path} className="flex items-center gap-2">
                    <span className={`num w-3 text-center font-semibold ${KIND_CLASS[f.kind] ?? 'text-fg-2'}`} title={t(`change.${f.kind}`)}>
                      {KIND_LETTER[f.kind]}
                    </span>
                    <span className="num min-w-0 flex-1 truncate text-fg-2" title={f.oldPath ? `${f.oldPath} → ${f.path}` : f.path}>
                      {f.path}
                    </span>
                    {f.additions !== undefined && <span className="num text-ok">+{f.additions}</span>}
                    {f.deletions !== undefined && <span className="num text-err">−{f.deletions}</span>}
                  </li>
                ))}
              </ul>
            )}
          </section>
          {canOperate && (
            <Button size="sm" variant="danger" icon={<RotateCcw size={13} />} onClick={() => onReset(commit)} className="self-start">
              {t('actions.resetHard')}
            </Button>
          )}
        </div>
      )}
    </aside>
  );
}
