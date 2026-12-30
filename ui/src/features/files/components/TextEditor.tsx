/**
 * The text editor of the explorer (CodeMirror 6, SDD §14.12): syntax by extension, search
 * and replace (⌘F), line numbers, the app's theme and ⌘S to save. Loaded lazily with the
 * first file that opens.
 */
import { closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { php } from '@codemirror/lang-php';
import { sql, MySQL } from '@codemirror/lang-sql';
import { bracketMatching, HighlightStyle, StreamLanguage, syntaxHighlighting, type LanguageSupport, type StreamParser } from '@codemirror/language';
import { css } from '@codemirror/legacy-modes/mode/css';
import { dockerFile } from '@codemirror/legacy-modes/mode/dockerfile';
import { javascript, json, typescript } from '@codemirror/legacy-modes/mode/javascript';
import { nginx } from '@codemirror/legacy-modes/mode/nginx';
import { properties } from '@codemirror/legacy-modes/mode/properties';
import { python } from '@codemirror/legacy-modes/mode/python';
import { shell } from '@codemirror/legacy-modes/mode/shell';
import { toml } from '@codemirror/legacy-modes/mode/toml';
import { html, xml } from '@codemirror/legacy-modes/mode/xml';
import { yaml } from '@codemirror/legacy-modes/mode/yaml';
import { highlightSelectionMatches, search, searchKeymap } from '@codemirror/search';
import { EditorState, RangeSetBuilder, type Extension } from '@codemirror/state';
import { Decoration, EditorView, highlightActiveLine, keymap, lineNumbers, ViewPlugin, type DecorationSet, type ViewUpdate } from '@codemirror/view';
import { tags } from '@lezer/highlight';
import { useEffect, useRef } from 'react';
import { isCatchAll, parseIgnore } from '@/lib/ignore';
import type { EditorLanguage } from '../model/languages';

const highlight = HighlightStyle.define([
  { tag: [tags.keyword, tags.controlKeyword, tags.definitionKeyword], color: 'var(--fg-info)', fontWeight: '600' },
  { tag: [tags.string, tags.special(tags.string), tags.regexp], color: 'var(--fg-ok)' },
  { tag: [tags.number, tags.bool, tags.null, tags.atom], color: 'var(--fg-warn)' },
  { tag: [tags.comment, tags.lineComment, tags.blockComment, tags.meta], color: 'var(--fg-3)', fontStyle: 'italic' },
  { tag: [tags.operator, tags.punctuation, tags.bracket], color: 'var(--fg-2)' },
  { tag: [tags.typeName, tags.className, tags.tagName], color: 'var(--phase-compressing)' },
  { tag: [tags.propertyName, tags.attributeName, tags.variableName, tags.definition(tags.variableName)], color: 'var(--fg-1)' },
  { tag: tags.heading, color: 'var(--fg-info)', fontWeight: '700' },
  { tag: tags.emphasis, fontStyle: 'italic' },
  { tag: tags.strong, fontWeight: '700' },
  { tag: tags.link, color: 'var(--fg-info)', textDecoration: 'underline' },
]);

const theme = EditorView.theme({
  '&': { height: '100%', fontSize: '13px', backgroundColor: 'transparent', color: 'var(--fg-1)' },
  '.cm-scroller': { fontFamily: 'var(--font-mono)', lineHeight: '1.6' },
  '.cm-content': { caretColor: 'var(--accent)', padding: '10px 0' },
  '.cm-gutters': { backgroundColor: 'var(--bg-1)', color: 'var(--fg-3)', border: 'none', paddingLeft: '6px' },
  '.cm-activeLine': { backgroundColor: 'var(--surface-hover)' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--fg-2)' },
  '&.cm-focused': { outline: 'none' },
  '.cm-selectionBackground, &.cm-focused .cm-selectionBackground, ::selection': { backgroundColor: 'color-mix(in oklab, var(--info) 28%, transparent) !important' },
  '.cm-cursor': { borderLeftColor: 'var(--accent)' },
  '.cm-matchingBracket': { backgroundColor: 'var(--surface-hover)', outline: '1px solid var(--border-2)' },
  '.cm-searchMatch': { backgroundColor: 'color-mix(in oklab, var(--line-warn) 30%, transparent)' },
  '.cm-searchMatch-selected': { backgroundColor: 'color-mix(in oklab, var(--line-warn) 55%, transparent)' },
  '.cm-panels': { backgroundColor: 'var(--bg-2)', color: 'var(--fg-1)', borderColor: 'var(--border-1)' },
  '.cm-panel.cm-search': { padding: '6px 10px', fontFamily: 'var(--font-sans)', fontSize: '12px' },
  '.cm-panel.cm-search input, .cm-panel.cm-search button': {
    fontFamily: 'inherit',
    fontSize: '12px',
    borderRadius: '6px',
    border: '1px solid var(--border-2)',
    backgroundColor: 'var(--bg-1)',
    color: 'var(--fg-1)',
    padding: '2px 8px',
    margin: '2px 4px 2px 0',
  },
  '.cm-panel.cm-search label': { color: 'var(--fg-2)', marginRight: '8px' },
  '.cm-tooltip': { backgroundColor: 'var(--bg-1)', border: '1px solid var(--border-2)', borderRadius: '6px' },
  // `.arkaignore`: an invalid rule is underlined in red, a rule that excludes everything in amber.
  '.cm-ignore-invalid': { textDecoration: 'underline wavy var(--line-err)', textUnderlineOffset: '3px', textDecorationSkipInk: 'none' },
  '.cm-ignore-catchall': { textDecoration: 'underline wavy var(--line-warn)', textUnderlineOffset: '3px', textDecorationSkipInk: 'none' },
});

/** A tiny Markdown highlighter (headings, code, emphasis, links). */
const markdown: StreamParser<{ code: boolean }> = {
  name: 'markdown',
  startState: () => ({ code: false }),
  token(stream, state) {
    if (stream.sol() && stream.match(/^```/)) {
      state.code = !state.code;
      stream.skipToEnd();
      return 'meta';
    }
    if (state.code) {
      stream.skipToEnd();
      return 'string';
    }
    if (stream.sol() && stream.match(/^#{1,6}\s.*/)) return 'heading';
    if (stream.match(/^`[^`]*`/)) return 'string';
    if (stream.match(/^\*\*[^*]+\*\*/)) return 'strong';
    if (stream.match(/^\*[^*]+\*/) || stream.match(/^_[^_]+_/)) return 'emphasis';
    if (stream.match(/^\[[^\]]*\]\([^)]*\)/)) return 'link';
    stream.next();
    return null;
  },
};

/** Apache: directives, sections and comments. */
const apache: StreamParser<unknown> = {
  name: 'apache',
  token(stream) {
    if (stream.sol() && stream.match(/^\s*#.*/)) return 'comment';
    if (stream.match(/^<\/?[A-Za-z]+/)) return 'tagName';
    if (stream.sol() && stream.match(/^\s*[A-Za-z]+/)) return 'keyword';
    if (stream.match(/^"[^"]*"/)) return 'string';
    if (stream.match(/^\d+/)) return 'number';
    stream.next();
    return null;
  },
};

/** `.arkaignore` / `.gitignore`: comments, `!`, anchors and glob characters (SDD §6.3.2). */
const arkaignore: StreamParser<unknown> = {
  name: 'arkaignore',
  token(stream) {
    if (stream.sol() && stream.match(/^\s*#.*/)) return 'comment';
    if (stream.sol() && stream.match('!')) return 'keyword';
    if (stream.match(/^\\./)) return 'string';
    if (stream.match(/^\[[^\]/]*\]/)) return 'atom';
    if (stream.match(/^\*\*|^\*|^\?/)) return 'operator';
    if (stream.match('/')) return 'punctuation';
    stream.next();
    return null;
  },
};

const invalidLine = Decoration.line({ class: 'cm-ignore-invalid', attributes: { 'data-ignore-issue': 'invalid' } });
const catchAllLine = Decoration.line({ class: 'cm-ignore-catchall', attributes: { 'data-ignore-issue': 'catchAll' } });

/** Underlines the rules that are not valid (and those that exclude everything), live. */
function ignoreChecks(view: EditorView): DecorationSet {
  const doc = view.state.doc;
  const { issues } = parseIgnore(doc.toString());
  const invalid = new Set(issues.map((i) => i.line));
  const builder = new RangeSetBuilder<Decoration>();
  for (let n = 1; n <= doc.lines; n++) {
    const line = doc.line(n);
    if (invalid.has(n)) builder.add(line.from, line.from, invalidLine);
    else if (isCatchAll(line.text)) builder.add(line.from, line.from, catchAllLine);
  }
  return builder.finish();
}

const ignoreLint = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = ignoreChecks(view);
    }
    update(u: ViewUpdate) {
      if (u.docChanged) this.decorations = ignoreChecks(u.view);
    }
  },
  { decorations: (v) => v.decorations },
);

function stream(parser: StreamParser<unknown>): Extension {
  return StreamLanguage.define(parser);
}

function languageExtension(language: EditorLanguage): Extension | LanguageSupport {
  switch (language) {
    case 'php':
      return php();
    case 'sql':
      return sql({ dialect: MySQL });
    case 'javascript':
      return stream(javascript);
    case 'typescript':
      return stream(typescript);
    case 'json':
      return stream(json);
    case 'yaml':
      return stream(yaml);
    case 'toml':
      return stream(toml);
    case 'env':
      return stream(properties);
    case 'nginx':
      return stream(nginx);
    case 'apache':
      return stream(apache);
    case 'markdown':
      return StreamLanguage.define(markdown);
    case 'shell':
      return stream(shell);
    case 'css':
      return stream(css);
    case 'html':
      return stream(html);
    case 'xml':
      return stream(xml);
    case 'python':
      return stream(python);
    case 'dockerfile':
      return stream(dockerFile);
    case 'arkaignore':
      return [stream(arkaignore), ignoreLint];
    case 'plain':
      return [];
  }
}

export interface TextEditorProps {
  /** The document when the editor mounts (and after "Recargar": a new `docKey`). */
  initial: string;
  /** Remounts the document (another file, or the server's content after "Recargar"). */
  docKey: string;
  language: EditorLanguage;
  label: string;
  onChange(value: string): void;
  onSave(): void;
}

export default function TextEditor({ initial, docKey, language, label, onChange, onSave }: TextEditorProps) {
  const host = useRef<HTMLDivElement>(null);
  const callbacks = useRef({ onChange, onSave });
  useEffect(() => {
    callbacks.current = { onChange, onSave };
  }, [onChange, onSave]);

  useEffect(() => {
    if (!host.current) return;
    const view = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: initial,
        extensions: [
          lineNumbers(),
          highlightActiveLine(),
          history(),
          bracketMatching(),
          closeBrackets(),
          search({ top: true }),
          highlightSelectionMatches(),
          keymap.of([
            { key: 'Mod-s', preventDefault: true, run: () => (callbacks.current.onSave(), true) },
            ...closeBracketsKeymap,
            ...searchKeymap,
            ...historyKeymap,
            indentWithTab,
            ...defaultKeymap,
          ]),
          languageExtension(language),
          syntaxHighlighting(highlight),
          theme,
          EditorView.contentAttributes.of({ 'aria-label': label, 'data-testid': 'file-editor' }),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) callbacks.current.onChange(u.state.doc.toString());
          }),
        ],
      }),
    });
    view.focus();
    return () => view.destroy();
    // One editor per document: `docKey` remounts it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [docKey, language]);

  return <div ref={host} className="h-full min-h-0 overflow-hidden" />;
}
