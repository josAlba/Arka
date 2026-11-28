import { describe, expect, it } from 'vitest';
import type { DestinationDto, TransferPreviewDto } from '@/lib/contracts-destinations';
import { defaultQuota, diskBar, GB, lowersBelowUse, quotaFractions, quotaLevel, sliderBounds } from './quota';
import { EMPTY_DRAFT, transferFraction, transferIssues, transferRequest, transferTargets, transferWarnings, withMode } from './transfer';

const preview = (patch: Partial<TransferPreviewDto> = {}): TransferPreviewDto => ({
  fromId: 'a',
  fromName: 'A',
  fromConnected: true,
  toId: 'b',
  toName: 'B',
  toConnected: true,
  sameLocation: false,
  busy: false,
  versions: 3,
  bytes: 3 * GB,
  alreadyPresent: 0,
  alreadyPresentBytes: 0,
  tooLarge: [],
  fits: true,
  estimatedSeconds: 30,
  estimateApproximate: true,
  plans: [],
  decrypts: false,
  reencrypts: false,
  needsUnlock: false,
  ...patch,
});

describe('maximum space', () => {
  it('levels: warning from warnAt, critical when full or refused', () => {
    const q = { maxBytes: 500 * GB, warnAtPercent: 90 };
    expect(quotaLevel(400 * GB, q)).toBe('ok');
    expect(quotaLevel(462 * GB, q)).toBe('low');
    expect(quotaLevel(500 * GB, q)).toBe('critical');
    expect(quotaLevel(100 * GB, q, true)).toBe('critical');
  });

  it('ring fractions only with a quota, clamped', () => {
    expect(quotaFractions({ usedByArka: 10 } as DestinationDto)).toBeNull();
    expect(quotaFractions({ usedByArka: 600 * GB, quota: { maxBytes: 500 * GB, whenFull: 'freeOldest', warnAtPercent: 80 } })).toEqual({ used: 1, warn: 0.8 });
  });

  it('slider bounds and the default limit', () => {
    expect(sliderBounds({ totalBytes: 2_000 * GB, usedByArka: 0 })).toEqual({ min: 1, max: 2000 });
    expect(sliderBounds({ usedByArka: 30 * GB })).toEqual({ min: 1, max: 100 });
    // S3 has no disk: up to 5 TB.
    expect(sliderBounds({ usedByArka: 30 * GB }, true)).toEqual({ min: 1, max: 5000 });
    expect(defaultQuota({ usedByArka: 0 }, true).maxBytes).toBe(100 * GB);
    expect(defaultQuota({ totalBytes: 2_000 * GB, usedByArka: 372 * GB })).toEqual({ maxBytes: 470 * GB, whenFull: 'freeOldest', warnAtPercent: 90 });
    expect(defaultQuota({ totalBytes: 64 * GB, usedByArka: 60 * GB }).maxBytes).toBe(64 * GB);
  });

  it('disk bar and lowering under use', () => {
    const bar = diskBar({ totalBytes: 100, freeBytes: 40, usedByArka: 30 }, 50);
    expect(bar?.arka).toBeCloseTo(0.3);
    expect(bar?.others).toBeCloseTo(0.3);
    expect(bar?.free).toBeCloseTo(0.4);
    expect(bar?.limit).toBeCloseTo(0.5);
    expect(diskBar({ usedByArka: 1 }, 1)).toBeNull();
    expect(lowersBelowUse(10, { maxBytes: 5 })).toBe(true);
  });
});

describe('transfer wizard', () => {
  it('copy never retargets nor removes the source', () => {
    const d = withMode({ ...EMPTY_DRAFT, removeSource: true }, 'copy');
    expect(d.retargetPlans).toBe(false);
    expect(d.removeSource).toBe(false);
    expect(withMode(d, 'move').retargetPlans).toBe(true);
  });

  it('builds the request with the scope', () => {
    expect(transferRequest('a', { ...EMPTY_DRAFT, toId: 'b' })).toEqual({ fromId: 'a', toId: 'b', mode: 'move', retargetPlans: true, removeSource: false });
    expect(transferRequest('a', { ...EMPTY_DRAFT, toId: 'b', scope: 'some', planIds: ['p'], mode: 'copy', removeSource: true }).planIds).toEqual(['p']);
    expect(transferRequest('a', { ...EMPTY_DRAFT, toId: 'b', mode: 'copy', removeSource: true }).removeSource).toBe(false);
  });

  it('issues block, warnings do not', () => {
    expect(transferIssues(preview(), EMPTY_DRAFT)).toEqual([]);
    expect(transferIssues(preview({ fits: false, toConnected: false, busy: true }), { ...EMPTY_DRAFT, scope: 'some' })).toEqual(['busy', 'toDisconnected', 'doesNotFit', 'noPlans']);
    expect(transferWarnings(preview({ versions: 0, tooLarge: [{ versionId: 'v', planId: 'p', planName: 'shop', createdAt: '', bytes: 5 * GB }] }))).toEqual(['tooLarge', 'nothingToCopy']);
  });

  it('targets exclude the source and disabled destinations', () => {
    const list = [{ id: 'a', enabled: true }, { id: 'b', enabled: false }, { id: 'c', enabled: true }] as DestinationDto[];
    expect(transferTargets(list, 'a').map((d) => d.id)).toEqual(['c']);
  });

  it('progress prefers the live sample', () => {
    expect(transferFraction({ bytesDone: 1, bytesTotal: 4, versionsTotal: 2 }, { bytesDone: 3, bytesTotal: 4 })).toBe(0.75);
    expect(transferFraction({ bytesDone: 0, bytesTotal: 0, versionsTotal: 0 })).toBe(1);
  });
});
