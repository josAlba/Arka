/**
 * The explorer window (SDD §14.13): a near full-screen workspace over the app with the
 * version in its header and the badge "Copia temporal · solo lectura · no afecta al
 * servidor". While the copy converts it shows the progress by table; once ready, the tables
 * on the left and the tabs Datos, SQL and Estructura. Closing deletes the temporary copy.
 */
import * as RadixDialog from '@radix-ui/react-dialog';
import { Code2, Database, Lock, Rows3, TableProperties, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { lazy, Suspense, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { IconButton, Tabs, Tooltip } from '@/design-system/primitives';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ExplorerSessionDto } from '@/lib/contracts-explorer';
import { errorText } from '@/lib/errors';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCloseExplorer, useExplorerLive, useExplorerSession } from '@/lib/ipc-explorer';
import { useToasts } from '@/shell/toasts';
import { useSqlTabs } from '../model/sqlTabs';
import { useExplorerUi } from '../store';
import { DataTab } from './DataTab';
import { PreparingView } from './PreparingView';
import { StructureTab } from './StructureTab';
import { TableList } from './TableList';

type View = 'data' | 'sql' | 'structure';

/** CodeMirror only loads when the SQL tab opens. */
const SqlTab = lazy(() => import('./SqlTab').then((m) => ({ default: m.SqlTab })));

export function ExplorerWindow() {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const explorerId = useExplorerUi((s) => s.explorerId);
  const closeWindow = useExplorerUi((s) => s.closeWindow);
  const close = useCloseExplorer();
  const toast = useToasts((s) => s.push);
  const session = useExplorerSession(explorerId);

  const onClose = () => {
    if (!explorerId) return;
    const id = explorerId;
    closeWindow();
    useSqlTabs.getState().drop(id);
    close.mutate(id, {
      onSuccess: () => toast({ tone: 'neutral', text: t('explorer.closed') }),
      onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
    });
  };

  const title = session.data ? t('explorer.window.title', { task: session.data.version.planName }) : t('explorer.entry.open');
  return (
    <RadixDialog.Root open={explorerId !== null} onOpenChange={(o) => !o && onClose()}>
      <AnimatePresence>
        {explorerId !== null && (
          <RadixDialog.Portal forceMount>
            <RadixDialog.Overlay asChild forceMount>
              <motion.div
                className="fixed inset-0 z-40 bg-[var(--scrim)] backdrop-blur-[2px]"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={reduced ? reducedPreset : quick}
              />
            </RadixDialog.Overlay>
            <RadixDialog.Content
              asChild
              forceMount
              aria-describedby={undefined}
              onOpenAutoFocus={(e) => {
                // Focus the workspace itself, not the first control (the badge's tooltip).
                e.preventDefault();
                (e.currentTarget as HTMLElement | null)?.focus();
              }}
              onEscapeKeyDown={(e) => {
                // Esc belongs to the editor, the menus and the inspector before the window.
                const target = e.target instanceof Element ? e.target : null;
                if (target?.closest('.cm-editor, [data-explorer-inspector], [role="menu"], input, select')) e.preventDefault();
              }}
            >
              <motion.div
                tabIndex={-1}
                className="fixed inset-3 z-40 flex flex-col overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float outline-none"
                initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.985, y: 12 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.99, y: 6 }}
                transition={reduced ? reducedPreset : spring.soft}
                data-testid="explorer-window"
              >
                <RadixDialog.Title className="sr-only">{title}</RadixDialog.Title>
                <Header session={session.data} onClose={onClose} />
                <div className="min-h-0 flex-1">
                  {session.isError ? (
                    <p role="alert" className="p-8 text-center text-sm text-fg-2">
                      {errorText(t, session.error)}
                    </p>
                  ) : session.data ? (
                    <Body session={session.data} />
                  ) : null}
                </div>
              </motion.div>
            </RadixDialog.Content>
          </RadixDialog.Portal>
        )}
      </AnimatePresence>
    </RadixDialog.Root>
  );
}

function Header({ session, onClose }: { session: ExplorerSessionDto | undefined; onClose: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const v = session?.version;
  return (
    <header className="flex shrink-0 items-center gap-3 border-b border-border-1 px-5 py-3">
      <span className="grid size-9 shrink-0 place-items-center rounded-md bg-tint-info text-info">
        <Database size={17} aria-hidden />
      </span>
      <div className="min-w-0 flex-1">
        <h2 className="truncate text-md font-semibold tracking-[-0.01em] text-fg-1">
          {v ? (
            <>
              <span className="num">{v.database ?? v.planName}</span>
              <span className="px-1.5 font-normal text-fg-3">·</span>
              <span className="font-normal text-fg-2">{v.serverName}</span>
            </>
          ) : (
            t('explorer.entry.open')
          )}
        </h2>
        {v && (
          <p className="num truncate text-xs text-fg-3">
            {formatDateTime(v.createdAt, locale)} · {v.engine === 'postgres' ? 'PostgreSQL' : 'MySQL'}
            {session?.dbBytes !== undefined && ` · ${t('explorer.window.size', { size: formatBytes(session.dbBytes, locale) })}`}
          </p>
        )}
      </div>
      <Tooltip content={t('explorer.badgeHint')}>
        <span
          className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full border border-info/30 bg-tint-info px-3 text-xs font-medium text-info"
          data-testid="readonly-badge"
          tabIndex={0}
        >
          <Lock size={12} aria-hidden />
          {t('explorer.badge')}
        </span>
      </Tooltip>
      <IconButton label={t('explorer.window.close')} icon={<X size={16} />} onClick={onClose} />
    </header>
  );
}

function Body({ session }: { session: ExplorerSessionDto }) {
  const { t } = useTranslation();
  const live = useExplorerLive((s) => s.progress[session.id]);
  const ready = session.state === 'ready';
  const [view, setView] = useState<View>('data');
  const [table, setTable] = useState<string | null>(null);

  if (!ready) return <PreparingView session={session} live={live} />;
  const current = session.tables.find((x) => x.name === table) ?? session.tables[0];
  return (
    <div className="grid h-full grid-cols-[248px_1fr] grid-rows-1">
      <TableList session={session} selected={current?.name ?? null} onSelect={(name) => setTable(name)} />
      <div className="flex min-w-0 flex-col">
        <div className="flex shrink-0 items-center border-b border-border-1 px-3">
          <Tabs
            label={t('explorer.window.tabs.label')}
            idPrefix="explorer"
            value={view}
            onChange={setView}
            items={[
              { value: 'data', label: t('explorer.window.tabs.data'), icon: <Rows3 size={14} aria-hidden /> },
              { value: 'sql', label: t('explorer.window.tabs.sql'), icon: <Code2 size={14} aria-hidden /> },
              { value: 'structure', label: t('explorer.window.tabs.structure'), icon: <TableProperties size={14} aria-hidden /> },
            ]}
          />
        </div>
        <div className="relative min-h-0 flex-1" role="tabpanel" id={`explorer-${view}`} aria-labelledby={`explorer-tab-${view}`}>
          {view === 'data' && current && <DataTab key={current.name} session={session} table={current} />}
          {view === 'sql' && (
            <Suspense fallback={null}>
              <SqlTab session={session} table={current} />
            </Suspense>
          )}
          {view === 'structure' && <StructureTab session={session} table={current} />}
        </div>
      </div>
    </div>
  );
}
