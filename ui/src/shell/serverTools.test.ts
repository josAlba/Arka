import { describe, expect, it } from 'vitest';
import type { TerminalTargetDto } from '@/lib/contracts-terminal';
import { soleCandidate, toolCandidates, type ToolServer } from './serverTools';

const web: ToolServer = { id: 'web', accesses: ['sftp', 'mysql'] };
const ftp: ToolServer = { id: 'ftp', accesses: ['ftp'] };
const db: ToolServer = { id: 'db', accesses: ['postgres'] };

const targets: TerminalTargetDto[] = [
  { serverId: 'web', kind: 'ssh', unavailable: null },
  { serverId: 'ftp', kind: null, unavailable: 'ftpOnly' },
  { serverId: 'db', kind: null, unavailable: 'databaseOnly' },
];

describe('server tools of the «Servidores» menu', () => {
  it('files: any SFTP, FTP or local access; the rest with their reason', () => {
    const c = toolCandidates('files', [web, ftp, db], undefined);
    expect(c.map((x) => x.reason)).toEqual([null, null, { ns: 'files', key: 'entry.noAccess' }]);
    expect(soleCandidate(c)).toBeNull();
    expect(soleCandidate(toolCandidates('files', [web, db], undefined))).toBe(web);
  });

  it('terminal: the targets say which can, and why not', () => {
    const c = toolCandidates('terminal', [web, ftp, db], targets);
    expect(c.map((x) => x.reason)).toEqual([null, { ns: 'terminal', key: 'unavailable.ftpOnly' }, { ns: 'terminal', key: 'unavailable.databaseOnly' }]);
    expect(soleCandidate(c)).toBe(web);
  });

  it('asks while loading, with none and with several', () => {
    expect(soleCandidate(toolCandidates('terminal', [web], undefined))).toBeNull();
    expect(soleCandidate(toolCandidates('terminal', [ftp, db], targets))).toBeNull();
    expect(soleCandidate(toolCandidates('files', [web, ftp], undefined))).toBeNull();
    expect(soleCandidate(toolCandidates('files', [], undefined))).toBeNull();
  });
});
