import { describe, expect, it } from 'vitest';
import { filterLines, linesText, LogRing } from './log-ring';

describe('log ring', () => {
  it('joins lines split across chunks, per stream', () => {
    const ring = new LogRing(100);
    expect(ring.push({ stream: 'stdout', text: 'hel' })).toBe(false);
    ring.push({ stream: 'stderr', text: 'boom\n' });
    ring.push({ stream: 'stdout', text: 'lo\nworld\r\n' });
    expect(ring.snapshot().map((l) => [l.stream, l.text])).toEqual([
      ['stderr', 'boom'],
      ['stdout', 'hello'],
      ['stdout', 'world'],
    ]);
    ring.push({ stream: 'stdout', text: 'tail without newline' });
    ring.flush();
    expect(ring.snapshot().at(-1)?.text).toBe('tail without newline');
  });

  it('keeps at most its capacity, dropping the oldest', () => {
    const ring = new LogRing(50);
    for (let i = 0; i < 500; i++) ring.push({ stream: 'stdout', text: `line ${i}\n` });
    const lines = ring.snapshot();
    expect(lines).toHaveLength(50);
    expect(ring.size).toBe(50);
    expect(lines[0]?.text).toBe('line 450');
    expect(lines.at(-1)?.text).toBe('line 499');
    // Ids keep increasing (stable keys).
    expect(lines.every((l, i) => i === 0 || l.id > (lines[i - 1]?.id ?? 0))).toBe(true);
  });

  it('splits the Docker timestamp off when asked', () => {
    const ring = new LogRing(10, true);
    ring.push({ stream: 'stdout', text: '2026-11-27T03:15:00.123456789Z ready for connections\nno stamp here\n' });
    const [a, b] = ring.snapshot();
    expect(a).toMatchObject({ ts: '2026-11-27T03:15:00.123456789Z', text: 'ready for connections' });
    expect(b?.ts).toBeUndefined();
    expect(linesText(ring.snapshot(), true)).toBe('2026-11-27T03:15:00.123456789Z ready for connections\nno stamp here');
    expect(linesText(ring.snapshot(), false)).toBe('ready for connections\nno stamp here');
  });

  it('filters ignoring case and accents', () => {
    const ring = new LogRing(10);
    ring.push({ stream: 'stdout', text: 'Conexión ABORTADA\nok\n' });
    expect(filterLines(ring.snapshot(), 'conexion abort').map((l) => l.text)).toEqual(['Conexión ABORTADA']);
    expect(filterLines(ring.snapshot(), '  ')).toHaveLength(2);
  });
});
