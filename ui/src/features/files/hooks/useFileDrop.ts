/**
 * Files dropped from the Finder / Explorer onto the explorer (SDD §14.12). Inside Tauri the
 * webview reports the real paths (`onDragDropEvent`, physical coordinates); in a browser
 * (the mock) the HTML5 drop only gives names, which the mock backend accepts as paths of a
 * demo desktop. The target is the folder row under the pointer (`data-drop-dir`) or the
 * current folder.
 */
import { useCallback, useEffect, useRef, useState, type DragEvent } from 'react';
import { isTauri } from '@/lib/tauri';

export interface DropTarget {
  /** The folder it would upload to. */
  dir: string;
}

/** The folder under a point of the window: a row with `data-drop-dir`, else the list's. */
export function dropDirAt(x: number, y: number): string | null {
  const el = typeof document !== 'undefined' ? document.elementFromPoint(x, y) : null;
  const row = el?.closest<HTMLElement>('[data-drop-dir]');
  return row?.dataset.dropDir ?? null;
}

export function useFileDrop(enabled: boolean, onDrop: (dir: string, paths: string[]) => void) {
  const [over, setOver] = useState<DropTarget | null>(null);
  const handler = useRef(onDrop);
  useEffect(() => {
    handler.current = onDrop;
  }, [onDrop]);

  // Tauri: the window gets the OS drag and drop (paths and position).
  useEffect(() => {
    if (!enabled || !isTauri()) return;
    let unlisten: (() => void) | undefined;
    let alive = true;
    void import('@tauri-apps/api/webview').then(({ getCurrentWebview }) =>
      getCurrentWebview()
        .onDragDropEvent((event) => {
          const p = event.payload;
          if (p.type === 'leave') {
            setOver(null);
            return;
          }
          const ratio = window.devicePixelRatio || 1;
          const dir = dropDirAt(p.position.x / ratio, p.position.y / ratio);
          if (p.type === 'drop') {
            setOver(null);
            if (dir && p.paths.length > 0) handler.current(dir, p.paths);
          } else {
            setOver(dir ? { dir } : null);
          }
        })
        .then((off) => {
          if (alive) unlisten = off;
          else off();
        }),
    );
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [enabled]);

  // Browser: HTML5 drag and drop of files.
  const onDragOver = useCallback(
    (e: DragEvent<HTMLElement>) => {
      if (!enabled || isTauri() || !Array.from(e.dataTransfer.types).includes('Files')) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'copy';
      const dir = dropDirAt(e.clientX, e.clientY);
      setOver((prev) => (prev?.dir === dir ? prev : dir ? { dir } : null));
    },
    [enabled],
  );
  const onDragLeave = useCallback((e: DragEvent<HTMLElement>) => {
    if (e.currentTarget.contains(e.relatedTarget as Node | null)) return; // moving between children
    setOver(null);
  }, []);
  const onDropEvent = useCallback(
    (e: DragEvent<HTMLElement>) => {
      if (!enabled || isTauri()) return;
      e.preventDefault();
      setOver(null);
      const dir = dropDirAt(e.clientX, e.clientY);
      const names = Array.from(e.dataTransfer.files).map((f) => f.name);
      if (dir && names.length > 0) handler.current(dir, names.map((n) => `/Users/demo/Escritorio/${n}`));
    },
    [enabled],
  );

  return { over, handlers: { onDragOver, onDragLeave, onDrop: onDropEvent } };
}
