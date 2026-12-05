import { describe, expect, it } from 'vitest';
import { THIS_MAC_DESTINATION, type DestinationDto, type VolumeDto } from '@/lib/contracts-destinations';
import { createMockBackend } from '@/lib/mock';
import { copyState, showsCopies } from './copies';
import {
  DEFAULT_TARGETS,
  groupDestinations,
  hasFourthColumn,
  onlyThisMac,
  presentedHostKey,
  spaceFractions,
  statusTone,
  targetIssues,
  targetsSummary,
  toggleCopy,
  unknownVolumes,
  withPrimary,
} from './destinations';
import { EMPTY, formIssues, formToDraft } from './wizardForm';

function list(): DestinationDto[] {
  const backend = createMockBackend({ autoStart: false });
  return backend.destinations.list([], []);
}

describe('destinations', () => {
  it('groups by En este Mac, Discos y pendrives, Red y Nube', () => {
    const groups = groupDestinations(list());
    expect(groups.map((g) => g.group)).toEqual(['thisMac', 'drives', 'network', 'cloud']);
    expect(groups[0]?.items.map((d) => d.id)).toEqual([THIS_MAC_DESTINATION]);
    expect(groups[3]?.items).toEqual([]);
  });

  it('only draws a fourth column with a destination besides Este Mac', () => {
    const all = list();
    expect(hasFourthColumn(all)).toBe(true);
    expect(hasFourthColumn(all.filter((d) => d.isDefault))).toBe(false);
    expect(hasFourthColumn(undefined)).toBe(false);
  });

  it('state tone: never only colour, but the tone follows the status', () => {
    const [mac, usb, nas] = list();
    expect(mac && statusTone(mac)).toBe('ok');
    expect(usb && statusTone(usb)).toBe('ok');
    expect(nas && statusTone(nas)).toBe('warn');
    expect(nas && statusTone({ ...nas, enabled: false })).toBe('neutral');
  });

  it('unknown volumes are mounted, not the system disk and not a destination', () => {
    const v = (over: Partial<VolumeDto>): VolumeDto => ({
      uuid: 'u',
      name: 'X',
      mountPoint: '/Volumes/X',
      kind: 'removable',
      suggestedKind: 'usbStick',
      fileSystem: 'exfat',
      totalBytes: 1,
      freeBytes: 1,
      readOnly: false,
      isSystem: false,
      ...over,
    });
    expect(unknownVolumes([v({}), v({ uuid: 's', isSystem: true }), v({ uuid: 'd', destinationId: 'dest' })]).map((x) => x.uuid)).toEqual(['u']);
    expect(unknownVolumes(undefined)).toEqual([]);
  });

  it('targets: one primary, copies toggle, issues and summary', () => {
    let t = toggleCopy(DEFAULT_TARGETS, 'usb', true);
    expect(t).toEqual([
      { destinationId: THIS_MAC_DESTINATION, role: 'primary' },
      { destinationId: 'usb', role: 'copy' },
    ]);
    t = withPrimary(t, 'usb');
    expect(t.filter((x) => x.role === 'primary').map((x) => x.destinationId)).toEqual(['usb']);
    expect(t.some((x) => x.destinationId === 'usb' && x.role === 'copy')).toBe(false);
    expect(targetIssues(t)).toEqual([]);
    expect(targetIssues([])).toContain('noPrimary');
    expect(targetIssues([...t, { destinationId: 'usb', role: 'copy' }])).toContain('duplicate');
    expect(toggleCopy(toggleCopy(DEFAULT_TARGETS, 'usb', true), 'usb', false)).toEqual(DEFAULT_TARGETS);
    const all = list();
    expect(onlyThisMac(DEFAULT_TARGETS, all)).toBe(true);
    expect(onlyThisMac(toggleCopy(DEFAULT_TARGETS, 'dest-usb-azul', true), all)).toBe(false);
    expect(targetsSummary(toggleCopy(DEFAULT_TARGETS, 'dest-usb-azul', true), all)).toEqual({ primary: 'Este Mac', copies: 1 });
  });

  it('space ring fractions', () => {
    const f = spaceFractions({ totalBytes: 100, freeBytes: 40, usedByArka: 20 });
    expect(f?.arka).toBeCloseTo(0.2);
    expect(f?.others).toBeCloseTo(0.4);
    expect(f?.free).toBeCloseTo(0.4);
    expect(spaceFractions({ usedByArka: 0 })).toBeNull();
  });
});

describe('copies of a version', () => {
  it('unknown states are failures; only more than Este Mac is shown', () => {
    expect(copyState('pending')).toBe('pending');
    expect(copyState('weird')).toBe('failed');
    expect(showsCopies(undefined)).toBe(false);
    const c = { destinationId: 'a', destinationName: 'A', kind: 'thisMac' as const, role: 'primary', state: 'available', encrypted: false };
    expect(showsCopies([c])).toBe(false);
    expect(showsCopies([c, { ...c, destinationId: 'b' }])).toBe(true);
  });
});

describe('destination wizard form', () => {
  it('a volume becomes a volume draft', () => {
    const f = { ...EMPTY, choice: { kind: 'volume' as const, uuid: 'U' }, name: 'Pendrive', root: ' Arka ' };
    expect(formToDraft(f)).toEqual({ kind: 'usbStick', location: { type: 'volume', volumeUuid: 'U', root: 'Arka' } });
    expect(formIssues(f)).toEqual([]);
  });

  it('a server needs host, user, a login and an absolute folder', () => {
    const f = { ...EMPTY, choice: { kind: 'sftp' as const }, kind: 'sftp' as const, name: 'NAS', remoteRoot: 'backups' };
    expect(formIssues(f)).toEqual(['hostRequired', 'userRequired', 'passwordRequired', 'rootAbsolute']);
    const ok = { ...f, host: ' nas.local ', user: 'arka', password: 'x', remoteRoot: '/backups' };
    expect(formToDraft(ok)).toEqual({
      kind: 'sftp',
      location: { type: 'remote', host: 'nas.local', access: { kind: 'sftp', port: 22, user: 'arka', auth: { method: 'password', password: 'x' } }, root: '/backups' },
    });
    expect(formToDraft(EMPTY)).toBeNull();
    expect(formIssues(EMPTY)).toContain('volumeRequired');
  });

  it('an SFTP destination can log in with a private key and its passphrase', () => {
    const f = {
      ...EMPTY,
      choice: { kind: 'sftp' as const },
      kind: 'sftp' as const,
      name: 'NAS',
      host: 'nas.local',
      user: 'arka',
      auth: 'key' as const,
      privateKeyPath: ' ~/.ssh/id_ed25519 ',
      passphrase: 'pp',
      remoteRoot: '/backups',
    };
    expect(formIssues(f)).toEqual([]);
    expect(formToDraft(f)).toEqual({
      kind: 'sftp',
      location: {
        type: 'remote',
        host: 'nas.local',
        access: { kind: 'sftp', port: 22, user: 'arka', auth: { method: 'privateKey', keyPath: '~/.ssh/id_ed25519', passphrase: 'pp' } },
        root: '/backups',
      },
    });
    expect(formIssues({ ...f, privateKeyPath: ' ' })).toContain('keyPathRequired');
  });
});

describe('host key of a remote destination (TOFU)', () => {
  it('a failed test with a key asks to confirm it; FTPS is a certificate', () => {
    expect(presentedHostKey({ ok: false, code: 'hostKeyUnknown', hostKey: 'SHA256:abc' }, 'sftp')).toEqual({
      subject: 'ssh',
      fingerprint: 'SHA256:abc',
      trusted: false,
      changed: false,
    });
    expect(presentedHostKey({ ok: false, code: 'hostKeyMismatch', hostKey: 'SHA256:x' }, 'ftp')).toMatchObject({ subject: 'certificate', changed: true });
    expect(presentedHostKey({ ok: true }, 'sftp')).toBeNull();
    expect(presentedHostKey({ ok: false, code: 'auth' }, 'sftp')).toBeNull();
  });

  it('the confirmed key travels with the draft', () => {
    const f = { ...EMPTY, choice: { kind: 'sftp' as const }, kind: 'sftp' as const, name: 'NAS', host: 'nas', user: 'u', remoteRoot: '/b', hostKey: 'SHA256:k' };
    const draft = formToDraft(f);
    expect(draft?.location.type === 'remote' && draft.location.hostKey).toBe('SHA256:k');
  });
});
