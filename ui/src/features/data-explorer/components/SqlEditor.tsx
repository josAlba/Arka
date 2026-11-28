/**
 * The SQL editor (CodeMirror 6, SQLite dialect): highlighting with the app's tokens,
 * autocompletion of the tables and columns of the explorer, history, bracket matching and
 * ⌘⏎ / Ctrl+⏎ to run.
 */
import { autocompletion, closeBrackets, closeBracketsKeymap, completionKeymap } from '@codemirror/autocomplete';
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands';
import { bracketMatching, HighlightStyle, syntaxHighlighting } from '@codemirror/language';
import { sql, SQLite } from '@codemirror/lang-sql';
import { Compartment, EditorState } from '@codemirror/state';
import { EditorView, keymap, lineNumbers, placeholder as placeholderExt } from '@codemirror/view';
import { tags } from '@lezer/highlight';
import { useEffect, useRef } from 'react';

const highlight = HighlightStyle.define([
  { tag: tags.keyword, color: 'var(--info)', fontWeight: '600' },
  { tag: [tags.string, tags.special(tags.string)], color: 'var(--line-active)' },
  { tag: [tags.number, tags.bool, tags.null], color: 'var(--line-warn)' },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], color: 'var(--fg-3)', fontStyle: 'italic' },
  { tag: [tags.operator, tags.punctuation], color: 'var(--fg-2)' },
  { tag: [tags.typeName, tags.standard(tags.name)], color: 'var(--phase-compressing)' },
  { tag: [tags.special(tags.name), tags.quote], color: 'var(--fg-1)' },
]);

const theme = EditorView.theme({
  '&': { height: '100%', fontSize: '13px', backgroundColor: 'transparent', color: 'var(--fg-1)' },
  '.cm-scroller': { fontFamily: 'var(--font-mono)', lineHeight: '1.6' },
  '.cm-content': { caretColor: 'var(--accent)', padding: '10px 0' },
  '.cm-gutters': { backgroundColor: 'transparent', color: 'var(--fg-3)', border: 'none', paddingLeft: '6px' },
  '.cm-activeLine': { backgroundColor: 'var(--surface-hover)' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--fg-2)' },
  '&.cm-focused': { outline: 'none' },
  '.cm-selectionBackground, &.cm-focused .cm-selectionBackground, ::selection': { backgroundColor: 'color-mix(in oklab, var(--info) 28%, transparent) !important' },
  '.cm-cursor': { borderLeftColor: 'var(--accent)' },
  '.cm-placeholder': { color: 'var(--fg-3)' },
  '.cm-matchingBracket': { backgroundColor: 'var(--surface-hover)', outline: '1px solid var(--border-2)' },
  '.cm-tooltip': { backgroundColor: 'var(--bg-1)', border: '1px solid var(--border-2)', borderRadius: '6px', boxShadow: 'var(--shadow-float)' },
  '.cm-tooltip-autocomplete > ul > li': { padding: '3px 10px', fontFamily: 'var(--font-mono)', fontSize: '12px' },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': { backgroundColor: 'color-mix(in oklab, var(--info) 22%, transparent)', color: 'var(--fg-1)' },
  '.cm-completionDetail': { color: 'var(--fg-3)', fontStyle: 'normal', marginLeft: '8px' },
});

export interface SqlEditorProps {
  value: string;
  onChange(value: string): void;
  onRun(): void;
  /** Table → columns, for the autocompletion. */
  schema: Record<string, string[]>;
  label: string;
  placeholder: string;
}

export function SqlEditor({ value, onChange, onRun, schema, label, placeholder }: SqlEditorProps) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const language = useRef(new Compartment());
  const callbacks = useRef({ onChange, onRun });
  useEffect(() => {
    callbacks.current = { onChange, onRun };
  }, [onChange, onRun]);

  useEffect(() => {
    if (!host.current) return;
    const v = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          history(),
          bracketMatching(),
          closeBrackets(),
          autocompletion({ icons: false }),
          keymap.of([
            { key: 'Mod-Enter', preventDefault: true, run: () => (callbacks.current.onRun(), true) },
            ...closeBracketsKeymap,
            ...completionKeymap,
            ...historyKeymap,
            ...defaultKeymap,
          ]),
          language.current.of(sql({ dialect: SQLite, schema, upperCaseKeywords: true })),
          syntaxHighlighting(highlight),
          theme,
          placeholderExt(placeholder),
          EditorView.lineWrapping,
          EditorView.contentAttributes.of({ 'aria-label': label, 'data-testid': 'sql-editor' }),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) callbacks.current.onChange(u.state.doc.toString());
          }),
        ],
      }),
    });
    view.current = v;
    v.focus();
    return () => {
      v.destroy();
      view.current = null;
    };
    // The editor is created once; the document and the schema follow below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const v = view.current;
    if (v && v.state.doc.toString() !== value) v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: value } });
  }, [value]);

  useEffect(() => {
    view.current?.dispatch({ effects: language.current.reconfigure(sql({ dialect: SQLite, schema, upperCaseKeywords: true })) });
  }, [schema]);

  return <div ref={host} className="h-full min-h-0 overflow-hidden" />;
}
