/**
 * Tab "Estructura" (SDD §14.13): the columns with their original and SQLite types, the keys
 * and indexes, the original `CREATE TABLE` of MySQL or PostgreSQL, the warnings of the
 * conversion and the objects not converted (views, routines and triggers) with their SQL.
 */
import { ChevronRight, KeyRound, TriangleAlert } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { ExplorerObjectDto, ExplorerSessionDto, ExplorerTableDto } from '@/lib/contracts-explorer';
import { KindIcon } from './Grid';

const KNOWN_KINDS = ['view', 'procedure', 'function', 'trigger', 'event', 'sequence', 'type'] as const;

export function StructureTab({ session, table }: { session: ExplorerSessionDto; table: ExplorerTableDto | undefined }) {
  const { t } = useTranslation();
  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex max-w-5xl flex-col gap-7 px-6 py-5">
        {table && (
          <>
            <section aria-label={t('explorer.structure.columns')}>
              <h3 className="mb-2 text-sm font-semibold text-fg-1">
                <span className="num">{table.name}</span> · {t('explorer.structure.columns')}
              </h3>
              <table className="w-full border-separate border-spacing-0 overflow-hidden rounded-md border border-border-1 text-sm" data-testid="structure-columns">
                <thead>
                  <tr className="bg-bg-2 text-left text-xs text-fg-3">
                    {(['column', 'original', 'sqlite', 'key', 'nullable'] as const).map((k) => (
                      <th key={k} className="border-b border-border-1 px-3 py-2 font-medium">
                        {t(`explorer.structure.${k}`)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {table.columns.map((c) => (
                    <tr key={c.name} className="hover:bg-hover/50" data-structure-column={c.name}>
                      <td className="border-b border-border-1 px-3 py-1.5">
                        <span className="flex items-center gap-2">
                          <KindIcon kind={c.kind} className="text-fg-3" />
                          <span className="num text-fg-1">{c.name}</span>
                          <span className="text-[11px] text-fg-3">{t(`explorer.kinds.${c.kind}`)}</span>
                        </span>
                      </td>
                      <td className="num border-b border-border-1 px-3 py-1.5 text-[12.5px] text-fg-2">{c.originalType}</td>
                      <td className="num border-b border-border-1 px-3 py-1.5 text-[12.5px]">
                        {c.sqliteType ? <span className="text-info">{c.sqliteType}</span> : <span className="text-fg-3 italic">{t('explorer.structure.noAffinity')}</span>}
                      </td>
                      <td className="border-b border-border-1 px-3 py-1.5">
                        {c.primaryKey && (
                          <span className="inline-flex items-center gap-1 rounded-full bg-tint-warn px-2 text-[11px] font-medium text-warn">
                            <KeyRound size={10} aria-hidden />
                            {t('explorer.structure.pk')}
                          </span>
                        )}
                      </td>
                      <td className="border-b border-border-1 px-3 py-1.5 text-xs text-fg-3">{c.nullable ? t('explorer.structure.yes') : t('explorer.structure.no')}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </section>

            <section aria-label={t('explorer.structure.indexes')}>
              <h3 className="mb-2 text-sm font-semibold text-fg-1">{t('explorer.structure.indexes')}</h3>
              {table.indexes.length === 0 ? (
                <p className="text-sm text-fg-3">{t('explorer.structure.noIndexes')}</p>
              ) : (
                <ul className="flex flex-wrap gap-2">
                  {table.indexes.map((i) => (
                    <li key={i.name} className="flex items-center gap-2 rounded-md border border-border-1 bg-bg-2 px-3 py-1.5 text-xs">
                      <span className="num text-fg-1">{i.name}</span>
                      <span className="num text-fg-3">({i.columns.join(', ')})</span>
                      {i.unique && <span className="rounded-full bg-tint-info px-1.5 text-[10px] text-info">{t('explorer.structure.unique')}</span>}
                      <span className={cx('rounded-full px-1.5 text-[10px]', i.created ? 'bg-tint-ok text-ok' : 'bg-hover text-fg-3')}>
                        {i.created ? t('explorer.structure.created') : t('explorer.structure.notCreated')}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            {table.warnings.length > 0 && (
              <ul className="flex flex-col gap-1.5" aria-label={t('explorer.window.warnings')}>
                {table.warnings.map((w) => (
                  <li key={w} className="flex items-start gap-2 text-xs text-fg-2">
                    <TriangleAlert size={13} className="mt-px shrink-0 text-warn" aria-hidden />
                    {w}
                  </li>
                ))}
              </ul>
            )}

            <section aria-label={t('explorer.structure.create')}>
              <h3 className="mb-2 text-sm font-semibold text-fg-1">{t('explorer.structure.create')}</h3>
              <pre className="num overflow-x-auto rounded-md border border-border-1 bg-bg-0/60 p-4 text-[12px] leading-relaxed text-fg-2" data-testid="create-original">
                {table.createSql}
              </pre>
            </section>
          </>
        )}

        <section aria-label={t('explorer.structure.objects')}>
          <h3 className="text-sm font-semibold text-fg-1">{t('explorer.structure.objects')}</h3>
          <p className="mt-0.5 mb-2 text-xs text-fg-3">{t('explorer.structure.objectsHint')}</p>
          {session.objects.length === 0 ? (
            <p className="text-sm text-fg-3">{t('explorer.structure.noObjects')}</p>
          ) : (
            <ul className="flex flex-col gap-1.5" data-testid="structure-objects">
              {session.objects.map((o) => (
                <ObjectRow key={`${o.kind}:${o.name}`} object={o} />
              ))}
            </ul>
          )}
        </section>
        {session.warnings.length > 0 && (
          <ul className="flex flex-col gap-1.5 pb-4">
            {session.warnings.map((w) => (
              <li key={w} className="flex items-start gap-2 text-xs text-fg-3">
                <TriangleAlert size={13} className="mt-px shrink-0 text-warn" aria-hidden />
                {w}
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

function ObjectRow({ object: o }: { object: ExplorerObjectDto }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const kind = KNOWN_KINDS.find((k) => k === o.kind) ?? 'other';
  return (
    <li className="rounded-md border border-border-1 bg-bg-2">
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex w-full items-center gap-2.5 px-3 py-2 text-left">
        <ChevronRight size={13} className={cx('text-fg-3 transition-transform duration-150', open && 'rotate-90')} aria-hidden />
        <span className="w-24 shrink-0 text-xs text-fg-3">{t(`explorer.structure.kinds.${kind}`)}</span>
        <span className="num text-[13px] text-fg-1">{o.name}</span>
      </button>
      {open && <pre className="num mx-3 mb-3 overflow-x-auto rounded-sm bg-bg-0/60 p-3 text-[12px] leading-relaxed text-fg-2">{o.sql}</pre>}
    </li>
  );
}
