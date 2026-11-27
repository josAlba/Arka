/**
 * The documents of the open editor tabs (ephemeral, zustand): what the editor shows now, the
 * text and stamp it was opened with, and a conflict found on save.
 */
import { create } from 'zustand';
import type { FileStampDto, LineEnding, TextEncoding } from '@/lib/contracts-files';

export interface EditorDoc {
  /** Bumped to remount the editor (open, "Recargar"). */
  docKey: number;
  /** What the editor shows (with `\n`). */
  content: string;
  /** As read from the server. */
  original: string;
  encoding: TextEncoding;
  lineEnding: LineEnding;
  bom: boolean;
  stamp: FileStampDto;
  secretLike: boolean;
  /** The last save found someone else's change (`null` stamp: the file was deleted). */
  conflict: { current: FileStampDto | null } | null;
}

interface Docs {
  docs: Record<string, EditorDoc>;
  load(key: string, doc: Omit<EditorDoc, 'docKey' | 'conflict'>): void;
  edit(key: string, content: string): void;
  saved(key: string, stamp: FileStampDto, encoding?: TextEncoding): void;
  conflict(key: string, current: FileStampDto | null): void;
  drop(key: string): void;
}

let seq = 0;

export const useEditorDocs = create<Docs>((set) => ({
  docs: {},
  load: (key, doc) => set((s) => ({ docs: { ...s.docs, [key]: { ...doc, docKey: ++seq, conflict: null } } })),
  edit: (key, content) =>
    set((s) => {
      const doc = s.docs[key];
      return doc ? { docs: { ...s.docs, [key]: { ...doc, content } } } : s;
    }),
  saved: (key, stamp, encoding) =>
    set((s) => {
      const doc = s.docs[key];
      return doc ? { docs: { ...s.docs, [key]: { ...doc, stamp, original: doc.content, conflict: null, ...(encoding ? { encoding } : {}) } } } : s;
    }),
  conflict: (key, current) =>
    set((s) => {
      const doc = s.docs[key];
      return doc ? { docs: { ...s.docs, [key]: { ...doc, conflict: { current } } } } : s;
    }),
  drop: (key) =>
    set((s) => {
      const docs = { ...s.docs };
      delete docs[key];
      return { docs };
    }),
}));

/** Latin-1 cannot hold the character. */
export function latin1Problem(content: string): boolean {
  for (const c of content) if ((c.codePointAt(0) ?? 0) > 0xff) return true;
  return false;
}
