/**
 * Pure helpers of the version index views (report, search, compare): permission strings,
 * tones of file statuses and changes, table sorting, the shared axis of the mini timelines
 * and the lazy tree's expanded set.
 */
import type { Tone } from '@/design-system/tone';
import type { FileChange, IndexFileKind, IndexFileStatus, ReportTableDto, RunPhase, SearchTimelineDto, VersionTrigger } from '@/lib/contracts';
import { PHASE_COLOR } from './labels';

/** `0o644` → `rw-r--r--` (setuid/setgid/sticky shown as `s`/`t`, like `ls -l`). Absent → `—`. */
export function permString(mode: number | undefined): string {
  if (mode === undefined) return '—';
  const bits = ['r', 'w', 'x'];
  let out = '';
  for (let who = 2; who >= 0; who--) {
    for (let b = 0; b < 3; b++) {
      const on = (mode >> (who * 3 + (2 - b))) & 1;
      out += on ? (bits[b] ?? '-') : '-';
    }
  }
  const special = (index: number, bit: number, letter: string) => {
    if (!(mode & bit)) return;
    const exec = out[index] === 'x';
    out = `${out.slice(0, index)}${exec ? letter : letter.toUpperCase()}${out.slice(index + 1)}`;
  };
  special(2, 0o4000, 's');
  special(5, 0o2000, 's');
  special(8, 0o1000, 't');
  return out;
}

/** `0o644` → `0644`. */
export function octal(mode: number | undefined): string {
  return mode === undefined ? '—' : `0${(mode & 0o7777).toString(8).padStart(3, '0')}`;
}

/** `l` for links, `d` for folders, `-` for files (the first column of `ls -l`). */
export function kindChar(kind: IndexFileKind): string {
  return kind === 'dir' ? 'd' : kind === 'symlink' ? 'l' : '-';
}

export const FILE_STATUS_TONE: Record<IndexFileStatus, Tone> = {
  stored: 'ok',
  skipped: 'off',
  vanished: 'warn',
  unreadable: 'err',
  changed: 'warn',
};

export const CHANGE_TONE: Record<FileChange, Tone> = { added: 'ok', modified: 'info', removed: 'err' };

/** Phase colour token (`--phase-*`); unknown phases (free text in the index) are neutral. */
export function phaseColor(phase: string): string {
  const colors: Readonly<Record<string, string>> = PHASE_COLOR;
  return colors[phase] ?? 'var(--fg-3)';
}

export type TableSortKey = 'name' | 'rows' | 'dataBytes' | 'indexBytes' | 'dumpBytes';
export type SortDir = 'asc' | 'desc';

/** Sorted copy; absent numbers go last whatever the direction, ties by name. */
export function sortTables(tables: readonly ReportTableDto[], key: TableSortKey, dir: SortDir): ReportTableDto[] {
  const sign = dir === 'asc' ? 1 : -1;
  return [...tables].sort((a, b) => {
    if (key === 'name') return sign * a.name.localeCompare(b.name);
    const x = a[key];
    const y = b[key];
    if (x === undefined && y === undefined) return a.name.localeCompare(b.name);
    if (x === undefined) return 1;
    if (y === undefined) return -1;
    return sign * (x - y) || a.name.localeCompare(b.name);
  });
}

export interface TimelineMark {
  versionId: string;
  createdAt: string;
  /** 0..1 on the shared axis. */
  x: number;
  changed: boolean;
  /** First appearance of the path (it is "changed" by definition). */
  first: boolean;
}

export interface TimelineAxis {
  from: number;
  to: number;
  rows: { path: string; changes: number; marks: TimelineMark[] }[];
}

/** Every timeline on one time axis (oldest left), so the dots of different paths line up. */
export function timelineAxis(timelines: readonly SearchTimelineDto[]): TimelineAxis {
  const all = timelines.flatMap((tl) => tl.points.map((p) => Date.parse(p.createdAt)));
  const from = all.length > 0 ? Math.min(...all) : 0;
  const to = all.length > 0 ? Math.max(...all) : 0;
  const span = to - from;
  return {
    from,
    to,
    rows: timelines.map((tl) => ({
      path: tl.path,
      changes: tl.changes,
      marks: [...tl.points]
        .sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt))
        .map((p, i) => ({
          versionId: p.versionId,
          createdAt: p.createdAt,
          x: span > 0 ? (Date.parse(p.createdAt) - from) / span : 0.5,
          changed: p.changed,
          first: i === 0,
        })),
    })),
  };
}

/** Opens or closes a folder of the lazy tree (closing also forgets the folders below it). */
export function toggleFolder(expanded: ReadonlySet<string>, path: string): Set<string> {
  const next = new Set(expanded);
  if (next.has(path)) {
    for (const p of expanded) if (p === path || p.startsWith(`${path}/`)) next.delete(p);
  } else next.add(path);
  return next;
}

/** "1–50 de 312": the window of a page. */
export function pageWindow(offset: number, count: number, total: number): { from: number; to: number } {
  return { from: total === 0 ? 0 : offset + 1, to: Math.min(total, offset + count) };
}

const RUN_PHASES: readonly RunPhase[] = ['preparing', 'extracting', 'compressing', 'verifying', 'storing', 'cataloging', 'retention', 'cleanup'];
const TRIGGERS: readonly VersionTrigger[] = ['manual', 'scheduled', 'retry'];
export const OBJECT_KINDS = ['view', 'procedure', 'function', 'trigger', 'event'] as const;
export type ObjectKind = (typeof OBJECT_KINDS)[number];

/** The index stores phases, triggers and object kinds as text: the known ones get a label. */
export function asRunPhase(phase: string): RunPhase | undefined {
  return RUN_PHASES.find((p) => p === phase);
}

export function asTrigger(trigger: string): VersionTrigger | undefined {
  return TRIGGERS.find((x) => x === trigger);
}

export function asObjectKind(kind: string): ObjectKind | undefined {
  return OBJECT_KINDS.find((k) => k === kind.toLowerCase());
}
