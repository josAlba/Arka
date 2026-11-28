/**
 * The lines of an open log stream (RF-32), in the browser only: a bounded ring (the oldest
 * lines fall off) fed by chunks that may split a line in two. Logs are never stored nor
 * sent anywhere else. Pure: the hook `useContainerLogs` owns one per stream.
 */
import type { ContainerLogChunk } from './contracts-containers';

export interface LogLine {
  /** Increasing id (stable key while the line is in the ring). */
  id: number;
  stream: ContainerLogChunk['stream'];
  text: string;
  /** Docker's `--timestamps` prefix, split off the text. */
  ts?: string;
}

/** Lines kept at most (the largest tail the backend serves). */
export const LOG_RING_CAPACITY = 5_000;

const STAMP = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z) (.*)$/s;

export class LogRing {
  private lines: LogLine[] = [];
  private nextId = 1;
  /** A line not ended yet, per stream (a chunk can stop in the middle of one). */
  private pending: Record<ContainerLogChunk['stream'], string> = { stdout: '', stderr: '' };

  constructor(
    readonly capacity = LOG_RING_CAPACITY,
    private readonly timestamps = false,
  ) {}

  /** Appends a chunk; returns whether a complete line was added. */
  push(chunk: ContainerLogChunk): boolean {
    const text = this.pending[chunk.stream] + chunk.text.replace(/\r\n/g, '\n');
    const parts = text.split('\n');
    this.pending[chunk.stream] = parts.pop() ?? '';
    for (const raw of parts) this.add(chunk.stream, raw);
    return parts.length > 0;
  }

  /** The stream ended: what was left without a newline becomes a line. */
  flush(): void {
    for (const stream of ['stdout', 'stderr'] as const) {
      if (this.pending[stream]) this.add(stream, this.pending[stream]);
      this.pending[stream] = '';
    }
  }

  private add(stream: LogLine['stream'], raw: string): void {
    const m = this.timestamps ? STAMP.exec(raw) : null;
    const line: LogLine = m ? { id: this.nextId++, stream, ts: m[1] ?? '', text: m[2] ?? '' } : { id: this.nextId++, stream, text: raw };
    this.lines.push(line);
    // Drop in batches (cheap) once it is clearly over the capacity.
    if (this.lines.length > this.capacity + Math.max(16, this.capacity >> 4)) this.lines = this.lines.slice(this.lines.length - this.capacity);
  }

  /** The lines, oldest first (at most `capacity`). */
  snapshot(): LogLine[] {
    return this.lines.length > this.capacity ? this.lines.slice(this.lines.length - this.capacity) : this.lines.slice();
  }

  get size(): number {
    return Math.min(this.lines.length, this.capacity);
  }
}

/** The lines that contain the search (case and accents ignored). */
export function filterLines(lines: readonly LogLine[], search: string): readonly LogLine[] {
  const q = fold(search.trim());
  if (!q) return lines;
  return lines.filter((l) => fold(l.text).includes(q));
}

function fold(s: string): string {
  return s.normalize('NFD').replace(/\p{Diacritic}/gu, '').toLowerCase();
}

/** The text to copy: one line each, with its timestamp when shown. */
export function linesText(lines: readonly LogLine[], withTimestamps: boolean): string {
  return lines.map((l) => (withTimestamps && l.ts ? `${l.ts} ${l.text}` : l.text)).join('\n');
}
