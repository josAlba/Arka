/**
 * Render of the line states (SDD §14.3): each state in the identity colour of its server with
 * its tonality, width and pattern; grey only for "disabled"; badges in the middle; reduced
 * motion without loops or glow.
 */
import { cleanup, render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { identityTones } from '@/design-system/identity';
import type { LineState } from '@/lib/contracts';
import { LineBadge } from './LineBadge';
import { LineStroke } from './LineStroke';

afterEach(cleanup);

const tones = identityTones('identity-11', 'dark');
const PATH = 'M 0 0 C 50 0, 50 40, 100 40';

function strokes(state: LineState, reduced = false) {
  const { container } = render(
    <svg>
      <LineStroke id={`l:${state}`} state={state} path={PATH} tones={tones} reduced={reduced} />
    </svg>,
  );
  return [...container.querySelectorAll('path')].map((p) => ({
    stroke: p.getAttribute('stroke'),
    width: p.getAttribute('stroke-width'),
    dash: p.getAttribute('stroke-dasharray'),
    className: p.getAttribute('class'),
    filter: (p as SVGPathElement).style.filter,
  }));
}

describe('LineStroke', () => {
  it('copying: vivid 3 px with a glow of the same colour', () => {
    const s = strokes('copying');
    expect(s.find((p) => p.width === '3')?.stroke).toBe(tones.vivid);
    expect(s.find((p) => p.filter.includes('blur'))?.stroke).toBe(tones.glow);
  });

  it('copying with reduced motion: vivid with static stripes, no glow', () => {
    const s = strokes('copying', true);
    expect(s.some((p) => p.filter.includes('blur'))).toBe(false);
    expect(s.find((p) => p.dash === '1.5 3.5')?.stroke).toBe(tones.vivid);
  });

  it('restoring: vivid like copying, with its own stripes when reduced', () => {
    expect(strokes('restoring').find((p) => p.width === '3')?.stroke).toBe(tones.vivid);
    expect(strokes('restoring', true).some((p) => p.dash === '3.5 1.5')).toBe(true);
  });

  it('healthy: base line plus the vivid heartbeat flash (none when reduced)', () => {
    const s = strokes('healthy');
    expect(s[0]?.stroke).toBe(tones.base);
    expect(s.find((p) => p.className === 'loop-heartbeat')?.stroke).toBe(tones.vivid);
    expect(strokes('healthy', true).some((p) => p.className === 'loop-heartbeat')).toBe(false);
  });

  it('pending: base dashes drifting', () => {
    expect(strokes('pending')[0]).toMatchObject({ stroke: tones.base, dash: '6 7', className: 'loop-pending' });
    expect(strokes('pending', true)[0]?.className).toBeNull();
  });

  it('warning and error: muted; error cut in the middle', () => {
    expect(strokes('warning')[0]?.stroke).toBe(tones.muted);
    expect(strokes('error')[0]).toMatchObject({ stroke: tones.muted, dash: '0.455 0.09 0.455' });
  });

  it('offline: faint long dashes; disabled: the only grey, dotted', () => {
    expect(strokes('offline')[0]).toMatchObject({ stroke: tones.faint, dash: '12 8' });
    expect(strokes('disabled')[0]).toMatchObject({ stroke: 'var(--line-off)', dash: '0.1 6' });
    for (const state of ['copying', 'restoring', 'healthy', 'pending', 'warning', 'error', 'offline'] as LineState[]) {
      expect(strokes(state).every((p) => p.stroke !== 'var(--line-off)' && !String(p.stroke).includes('line-err'))).toBe(true);
    }
  });
});

describe('LineBadge', () => {
  it('error ✕ red, warning ⚠ amber, offline ⦸ with the time and restoring ⟲', () => {
    const { container } = render(
      <div>
        <LineBadge kind="cut" x={0} y={0} dimmed={false} reduced tones={tones} />
        <LineBadge kind="warn" x={0} y={0} dimmed={false} reduced tones={tones} />
        <LineBadge kind="offline" x={0} y={0} dimmed={false} reduced tones={tones} offlineSince="2026-11-26T10:42:00Z" />
        <LineBadge kind="restore" x={0} y={0} dimmed={false} reduced tones={tones} />
      </div>,
    );
    const label = (kind: string) => container.querySelector(`[data-line-badge="${kind}"] [role="img"]`)?.getAttribute('aria-label');
    expect(label('cut')).toBe('Línea cortada: la última copia falló');
    expect(container.querySelector('[data-line-badge="cut"] .bg-err')).not.toBeNull();
    expect(container.querySelector('[data-line-badge="warn"] .bg-warn')).not.toBeNull();
    expect(label('offline')).toMatch(/^sin conexión desde \d{2}:\d{2}$/);
    expect(label('restore')).toBe('Restaurando');
  });
});
