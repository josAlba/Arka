/**
 * The editor of the explorer (SDD §14.12): one tab per open file (a dot = unsaved changes),
 * CodeMirror with the syntax of its extension, the encoding / line endings / BOM it keeps,
 * a discreet warning on files that usually hold secrets, ⌘S, and the conflict when someone
 * changed the file on the server: "Ver diferencias", "Sobrescribir" o "Recargar".
 */
import { Circle, FileWarning, Save, ShieldAlert, X } from 'lucide-react';
import { lazy, Suspense, useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, ConfirmDialog, Dialog } from '@/design-system/primitives';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { getBackend } from '@/lib/ipc';
import { useDownload, useSaveTextFile, useTextFile } from '@/lib/ipc-files';
import { useToasts } from '@/shell/toasts';
import { latin1Problem, useEditorDocs } from '../docs';
import { fileErrorText } from '../model/errors';
import { languageOf } from '../model/languages';
import { useFilesUi, type EditorTab } from '../store';
import { DiffView } from './DiffView';
import { IgnoreChecks } from './IgnoreChecks';

const TextEditor = lazy(() => import('./TextEditor'));

export function EditorPane() {
  const { t } = useTranslation('files');
  const tabs = useFilesUi((s) => s.tabs);
  const active = useFilesUi((s) => s.activeTab);
  const setActive = useFilesUi((s) => s.setActiveTab);
  const closeTab = useFilesUi((s) => s.closeTab);
  const [closing, setClosing] = useState<EditorTab | null>(null);
  const tab = tabs.find((x) => x.key === active) ?? tabs[0];
  if (!tab) return null;
  const close = (x: EditorTab) => {
    if (x.dirty) setClosing(x);
    else {
      closeTab(x.key);
      useEditorDocs.getState().drop(x.key);
    }
  };
  return (
    <section className="flex min-w-0 flex-1 flex-col border-l border-border-1 bg-bg-0" aria-label={t('editor.tabs')} data-testid="editor-pane">
      <div role="tablist" aria-label={t('editor.tabs')} className="flex shrink-0 items-end gap-0.5 overflow-x-auto border-b border-border-1 bg-bg-1 px-2 pt-1.5">
        {tabs.map((x) => (
          <div
            key={x.key}
            className={`group flex max-w-[220px] items-center gap-1.5 rounded-t-sm px-3 py-1.5 text-xs ${x.key === tab.key ? 'bg-bg-0 text-fg-1' : 'text-fg-3 hover:text-fg-1'}`}
          >
            <button type="button" role="tab" aria-selected={x.key === tab.key} className="num truncate outline-none focus-visible:underline" onClick={() => setActive(x.key)} title={x.path}>
              {x.name}
            </button>
            {x.dirty && <Circle size={7} className="shrink-0 fill-current text-accent" aria-label={t('editor.unsaved')} />}
            <button type="button" aria-label={t('editor.close', { name: x.name })} className="grid size-4 place-items-center rounded-[3px] opacity-60 hover:bg-hover hover:opacity-100" onClick={() => close(x)}>
              <X size={11} aria-hidden />
            </button>
          </div>
        ))}
      </div>
      <EditorBody key={tab.key} tab={tab} />
      <ConfirmDialog
        open={closing !== null}
        onOpenChange={(o) => !o && setClosing(null)}
        title={t('editor.unsaved')}
        confirmLabel={t('editor.discard')}
        onConfirm={() => {
          if (closing) {
            closeTab(closing.key);
            useEditorDocs.getState().drop(closing.key);
          }
          setClosing(null);
        }}
      >
        {t('editor.closeUnsaved', { name: closing?.name ?? '' })}
      </ConfirmDialog>
    </section>
  );
}

function EditorBody({ tab }: { tab: EditorTab }) {
  const { t } = useTranslation('files');
  const { t: tt } = useTranslation();
  const locale = useLocale();
  const toast = useToasts((s) => s.push);
  const setDirty = useFilesUi((s) => s.setDirty);
  const doc = useEditorDocs((s) => s.docs[tab.key]);
  const file = useTextFile(doc ? null : { serverId: tab.serverId, access: tab.access, path: tab.path });
  const save = useSaveTextFile();
  const download = useDownload();
  const [diff, setDiff] = useState<string | null>(null);

  // First load: the document of the tab.
  useEffect(() => {
    const f = file.data;
    if (f?.kind === 'text' && !useEditorDocs.getState().docs[tab.key]) {
      useEditorDocs.getState().load(tab.key, {
        content: f.content,
        original: f.content,
        encoding: f.encoding,
        lineEnding: f.lineEnding,
        bom: f.bom,
        stamp: f.stamp,
        secretLike: f.secretLike,
      });
    }
  }, [file.data, tab.key]);

  const onChange = useCallback(
    (content: string) => {
      useEditorDocs.getState().edit(tab.key, content);
      const d = useEditorDocs.getState().docs[tab.key];
      setDirty(tab.key, d ? d.content !== d.original : false);
    },
    [tab.key, setDirty],
  );

  const doSave = useCallback(
    (force: boolean, asUtf8 = false) => {
      const d = useEditorDocs.getState().docs[tab.key];
      if (!d || save.isPending) return;
      const encoding = asUtf8 ? 'utf8' : d.encoding;
      save.mutate(
        { serverId: tab.serverId, access: tab.access, path: tab.path, content: d.content, encoding, lineEnding: d.lineEnding, bom: d.bom, force, ...(force ? {} : { expected: d.stamp }) },
        {
          onSuccess: (outcome) => {
            if (outcome.outcome === 'saved') {
              useEditorDocs.getState().saved(tab.key, outcome.stamp, encoding);
              setDirty(tab.key, false);
              toast({ tone: 'ok', text: t('editor.saved', { name: tab.name }) });
            } else {
              useEditorDocs.getState().conflict(tab.key, outcome.current ?? null);
            }
          },
          onError: (e) => toast({ tone: 'err', text: t('toast.failed', { message: fileErrorText(tt, t, e) }) }),
        },
      );
    },
    [save, tab, setDirty, toast, t, tt],
  );

  const reload = async () => {
    try {
      const f = await getBackend().openTextFile({ serverId: tab.serverId, access: tab.access, path: tab.path });
      if (f.kind !== 'text') return;
      useEditorDocs.getState().load(tab.key, { content: f.content, original: f.content, encoding: f.encoding, lineEnding: f.lineEnding, bom: f.bom, stamp: f.stamp, secretLike: f.secretLike });
      setDirty(tab.key, false);
    } catch (e) {
      toast({ tone: 'err', text: t('toast.failed', { message: fileErrorText(tt, t, e) }) });
    }
  };

  const showDiff = async () => {
    try {
      const f = await getBackend().openTextFile({ serverId: tab.serverId, access: tab.access, path: tab.path });
      setDiff(f.kind === 'text' ? f.content : '');
    } catch (e) {
      toast({ tone: 'err', text: t('toast.failed', { message: fileErrorText(tt, t, e) }) });
    }
  };

  if (!doc) {
    const f = file.data;
    if (file.isError) return <Notice icon={<FileWarning size={18} />} text={fileErrorText(tt, t, file.error)} />;
    if (!f) return <Notice text={t('editor.loading', { name: tab.name })} />;
    if (f.kind === 'binary') return <Notice icon={<FileWarning size={18} />} text={t('editor.binary', { name: f.name })} />;
    if (f.kind === 'tooLarge') {
      return (
        <Notice icon={<FileWarning size={18} />} text={t('editor.tooLarge', { name: f.name, size: formatBytes(f.size, locale), limit: formatBytes(f.limit, locale) })}>
          <Button size="sm" onClick={() => download.mutate({ serverId: tab.serverId, access: tab.access, paths: [tab.path] })}>
            {t('editor.downloadInstead')}
          </Button>
        </Notice>
      );
    }
    return <Notice text={t('editor.loading', { name: tab.name })} />;
  }

  const unencodable = doc.encoding === 'latin1' && latin1Problem(doc.content);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {doc.secretLike && (
        <p className="flex items-center gap-2 border-b border-border-1 bg-tint-warn px-4 py-1.5 text-xs text-fg-1" data-testid="secret-warning">
          <ShieldAlert size={13} aria-hidden className="shrink-0 text-warn" />
          {t('editor.secret')}
        </p>
      )}
      {doc.conflict && (
        <div role="alert" className="flex flex-wrap items-center gap-2 border-b border-border-1 bg-tint-err px-4 py-2 text-xs text-fg-1" data-testid="save-conflict">
          <FileWarning size={14} aria-hidden className="shrink-0 text-err" />
          <span className="flex-1">{doc.conflict.current ? t('editor.conflict.title', { name: tab.name }) : t('editor.conflict.deleted', { name: tab.name })}</span>
          {doc.conflict.current && (
            <Button size="sm" variant="ghost" onClick={() => void showDiff()}>
              {t('editor.conflict.diff')}
            </Button>
          )}
          <Button size="sm" variant="danger" onClick={() => doSave(true)}>
            {t('editor.conflict.overwrite')}
          </Button>
          {doc.conflict.current && (
            <Button size="sm" variant="secondary" onClick={() => void reload()}>
              {t('editor.conflict.reload')}
            </Button>
          )}
        </div>
      )}
      <div className="min-h-0 flex-1">
        <Suspense fallback={<Notice text={t('editor.loading', { name: tab.name })} />}>
          <TextEditor initial={doc.content} docKey={`${tab.key}#${doc.docKey}`} language={languageOf(tab.name)} label={t('editor.label', { name: tab.name })} onChange={onChange} onSave={() => doSave(false)} />
        </Suspense>
      </div>
      {languageOf(tab.name) === 'arkaignore' && (
        <div className="max-h-28 shrink-0 overflow-y-auto border-t border-border-1 bg-bg-1 px-4 py-2">
          <IgnoreChecks text={doc.content} dir={tab.path.slice(0, tab.path.lastIndexOf('/')) || '/'} />
        </div>
      )}
      <footer className="num flex shrink-0 items-center gap-3 border-t border-border-1 bg-bg-1 px-4 py-1.5 text-[11px] text-fg-3">
        <span>{t(`editor.encoding.${doc.encoding}`)}{doc.bom ? ` · ${t('editor.bom')}` : ''}</span>
        <span>{t(`editor.lineEnding.${doc.lineEnding}`)}</span>
        <span>{t('editor.lines', { count: doc.content.split('\n').length })}</span>
        <span className="truncate" title={tab.path}>{tab.path}</span>
        <span className="flex-1" />
        {unencodable && (
          <span className="flex items-center gap-2 text-warn">
            {t('editor.latin1Unencodable')}
            <Button size="sm" variant="ghost" onClick={() => doSave(false, true)}>
              {t('editor.saveAsUtf8')}
            </Button>
          </span>
        )}
        <Button size="sm" variant="primary" icon={<Save size={12} />} disabled={!tab.dirty || save.isPending || unencodable} onClick={() => doSave(false)}>
          {save.isPending ? t('editor.saving') : t('editor.save')}
        </Button>
      </footer>
      <Dialog open={diff !== null} onOpenChange={(o) => !o && setDiff(null)} size="xl" title={t('diff.title', { name: tab.name })}>
        {diff !== null && <DiffView before={diff} after={doc.content} beforeLabel={t('diff.left')} afterLabel={t('diff.right')} />}
      </Dialog>
    </div>
  );
}

function Notice({ text, icon, children }: { text: string; icon?: React.ReactNode; children?: React.ReactNode }) {
  return (
    <div className="grid flex-1 place-items-center p-8">
      <div className="flex max-w-md flex-col items-center gap-3 text-center text-sm text-fg-2">
        {icon && <span className="text-fg-3">{icon}</span>}
        <p>{text}</p>
        {children}
      </div>
    </div>
  );
}

