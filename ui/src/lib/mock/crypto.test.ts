import { describe, expect, it } from 'vitest';
import { createMockBackend } from './index';
import { MOCK_ENCRYPTION_PASSWORD, MOCK_RECOVERY_WORDS, NAS_ID, USB_ID } from './destinations';

function setup() {
  return createMockBackend({ autoStart: false, engine: { autoEveryMs: 0, latencyMs: 0 } });
}

describe('mock encryption (2B-crypt)', () => {
  it('the pen drive encrypts and starts locked; unlock checks the password', async () => {
    const b = setup();
    const usb = (await b.listDestinations()).find((d) => d.id === USB_ID);
    expect(usb?.encrypted).toBe(true);
    expect(usb?.encryption?.unlocked).toBe(false);
    await expect(b.unlockDestination(USB_ID, { password: 'otra' }, false)).rejects.toThrow('wrong_password');
    await expect(b.unlockDestination(USB_ID, { recoveryKey: 'uno dos' }, false)).rejects.toThrow('invalid_recovery_key');
    await b.unlockDestination(USB_ID, { recoveryKey: MOCK_RECOVERY_WORDS.join(' ').toUpperCase() }, false);
    expect((await b.listDestinations()).find((d) => d.id === USB_ID)?.encryption?.unlocked).toBe(true);
    await b.lockDestination(USB_ID);
    expect((await b.listDestinations()).find((d) => d.id === USB_ID)?.encryption?.unlocked).toBe(false);
  });

  it('a version kept only in the locked pen drive cannot be restored until it is unlocked', async () => {
    const b = setup();
    const versions = await b.listVersions({ planIds: ['plan-www'] }, { offset: 0, limit: 50 });
    const v = versions.items.find((x) => x.copies?.some((c) => c.destinationId === USB_ID && c.state === 'available'));
    expect(v?.copies?.find((c) => c.destinationId === USB_ID)?.encrypted).toBe(true);
    b.destinations.loseFromThisMac(v?.id ?? '');
    const req = { items: [{ versionId: v?.id ?? '', target: { kind: 'localFolder' as const, path: '/Users/test/restored', conflict: 'overwrite' as const, subset: [] } }], safetyBackup: false };
    await expect(b.startRestore(req)).rejects.toMatchObject({ code: 'destination_locked', details: USB_ID });
    await b.unlockDestination(USB_ID, { password: MOCK_ENCRYPTION_PASSWORD }, false);
    await expect(b.startRestore(req)).resolves.toBeTruthy();
  });

  it('enable, change the password, rotate and disable', async () => {
    const b = setup();
    const sheet = await b.prepareDestinationEncryption();
    expect(sheet.words).toHaveLength(24);
    await expect(b.enableDestinationEncryption(NAS_ID, 'corta', sheet.words.join(' '), false)).rejects.toThrow();
    // The NAS is disconnected: nothing can be written there.
    await expect(b.enableDestinationEncryption(NAS_ID, 'Una-Clave-Larga-2026', sheet.words.join(' '), false)).rejects.toThrow('unavailable');
    await b.unlockDestination(USB_ID, { password: MOCK_ENCRYPTION_PASSWORD }, true);
    await b.changeDestinationPassword(USB_ID, { password: MOCK_ENCRYPTION_PASSWORD }, 'Nueva-Clave-Larga-2026', false);
    await b.rotateDestinationKey(USB_ID, 'Nueva-Clave-Larga-2026', sheet.words.join(' '));
    const rotated = (await b.listDestinations()).find((d) => d.id === USB_ID);
    expect(rotated?.encryption?.previousKeys).toBe(1);
    await b.disableDestinationEncryption(USB_ID);
    expect((await b.listDestinations()).find((d) => d.id === USB_ID)?.encrypted).toBe(false);
  });

  it('transfers in clear need a confirmation and the source unlocked', async () => {
    const b = setup();
    const preview = await b.previewDestinationTransfer({ fromId: USB_ID, toId: '00000000-0000-7000-8000-000000000001', mode: 'copy' });
    expect(preview.decrypts).toBe(true);
    expect(preview.needsUnlock).toBe(true);
    const req = { fromId: USB_ID, toId: '00000000-0000-7000-8000-000000000001', mode: 'copy' as const, retargetPlans: false, removeSource: false };
    await expect(b.transferDestination(req)).rejects.toThrow('decrypt_not_confirmed');
    await expect(b.transferDestination({ ...req, allowDecrypt: true })).rejects.toThrow('destination_locked');
  });
});

describe('mock speed (2B-speed)', () => {
  it('tiers and advice', async () => {
    const b = setup();
    const list = await b.listDestinations();
    expect(list.map((d) => d.speed.tier ?? 'unmeasured')).toEqual(['lightning', 'normal', 'turtle']);
    expect(list.find((d) => d.id === USB_ID)?.speed.degraded).toBe(true);
    const advice = await b.getDestinationAdvice('plan-shop');
    expect(advice.recommendedPrimary).toBe('00000000-0000-7000-8000-000000000001');
    expect(advice.recommendedOffsite).toBe(NAS_ID);
    const nas = advice.destinations.find((d) => d.destinationId === NAS_ID);
    expect(nas?.slowPrimary).toBe(true);
    expect(nas?.unreliablePrimary).toBe(true);
    const test = await b.testDestination({ destinationId: USB_ID }, true);
    expect(test.speedTier).toBe('normal');
  });
});

describe('mock recovery (SDD §16.2)', () => {
  it('finds the encrypted repository on the pen drive, opens it and imports with the secrets', async () => {
    const b = createMockBackend({ autoStart: false, empty: true, engine: { autoEveryMs: 0, latencyMs: 0 } });
    // An empty Arka still sees its volumes: the KINGSTON pen drive is not seeded there.
    const sources = await b.detectRecoverySources();
    expect(sources.every((s) => !s.encrypted || s.volumeUuid !== undefined)).toBe(true);
    const seeded = setup();
    const found = (await seeded.detectRecoverySources()).find((s) => s.volumeUuid !== undefined);
    expect(found?.encrypted).toBe(true);
    expect(found?.hasConfig).toBe(true);
    const source = { volumeUuid: found?.volumeUuid ?? '', root: found?.root ?? '' };
    await expect(seeded.openRecoverySource(source, undefined, false)).rejects.toMatchObject({ code: 'destination_locked' });
    const id = await seeded.openRecoverySource(source, { password: MOCK_ENCRYPTION_PASSWORD }, false);
    const snap = await seeded.getRecoverySnapshot(id);
    expect(snap.encrypted).toBe(true);
    expect(snap.xml).toContain('arka-config');
    const preview = await seeded.previewImport(snap.xml ?? '', snap.secretsPassword ?? null);
    expect(preview.needsPassword).toBe(false);
  });
});
