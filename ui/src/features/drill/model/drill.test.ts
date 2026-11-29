import { describe, expect, it } from 'vitest';
import i18n from '@/i18n';
import type { VersionDrillDto } from '@/lib/contracts-drill';
import { activeDrillOf, badgeText, cadenceText, checkedText, drillSentence, drillTone, phaseFraction, reasonText } from './drill';

const t = i18n.getFixedT('es', 'drill');
const NOW = Date.parse('2026-11-28T10:00:00Z');

function drill(partial: Partial<VersionDrillDto>): VersionDrillDto {
  return {
    drillId: 'd1',
    outcome: 'passed',
    method: 'sqlite',
    reduced: false,
    checked: 42,
    total: 42,
    finishedAt: '2026-11-25T10:00:00Z',
    ...partial,
  };
}

describe('restore drill texts', () => {
  it('a passed drill is green and says when and what it checked', () => {
    const d = drill({});
    expect(drillTone(d)).toBe('ok');
    expect(badgeText(t, d, NOW, 'es')).toBe('Probada hace 3 d');
    expect(drillSentence(t, d, NOW, 'es')).toBe('Restauración probada hace 3 d · 42 tablas comprobadas');
  });

  it('a reduced check says so', () => {
    const d = drill({ method: 'archive', reduced: true });
    expect(badgeText(t, d, NOW, 'es')).toBe('Comprobación reducida');
    expect(drillSentence(t, d, NOW, 'es')).toContain('comprobación reducida');
  });

  it('a failure is red with its reason; a skip is amber and never a failure', () => {
    const failed = drill({ outcome: 'failed', reason: 'La tabla `orders` tiene 3 filas y la copia tenía 4' });
    expect(drillTone(failed)).toBe('err');
    expect(drillSentence(t, failed, NOW, 'es')).toContain('La tabla `orders` tiene 3 filas');
    const skipped = drill({ outcome: 'skipped', reason: 'destinationLocked', checked: 0 });
    expect(drillTone(skipped)).toBe('warn');
    expect(reasonText(t, skipped)).toContain('contraseña');
    expect(badgeText(t, skipped, NOW, 'es')).toBe('Prueba sin hacer');
  });

  it('counts files of a sample and entries of a zip', () => {
    expect(checkedText(t, { method: 'fileSample', checked: 60, total: 1204 }, 'es')).toBe('60 de 1204 ficheros extraídos y comprobados');
    expect(checkedText(t, { method: 'archive', checked: 1, total: 1 }, 'es')).toBe('1 entrada del zip leída');
    expect(checkedText(t, { method: 'testServer', checked: 3, total: 3 }, 'es')).toBe('3 tablas comprobadas en el servidor de pruebas');
  });

  it('finds the running drill of a version and its progress', () => {
    const status = { drills: [{ drillId: 'x', versionId: 'v1', planId: 'p', trigger: 'manual' as const, phase: 'restoring' as const, done: 3, total: 4 }] };
    const active = activeDrillOf(status, 'v1');
    expect(active?.drillId).toBe('x');
    expect(activeDrillOf(status, 'v2')).toBeUndefined();
    expect(phaseFraction(active!)).toBe(0.75);
    expect(phaseFraction({ ...active!, total: undefined })).toBeUndefined();
  });

  it('describes the cadence of a task', () => {
    expect(cadenceText(t, { cadence: { mode: 'inherit' }, effectiveEveryDays: 30 })).toBe('Cada 30 días');
    expect(cadenceText(t, { cadence: { mode: 'off' } })).toBe('Nunca');
  });
});
