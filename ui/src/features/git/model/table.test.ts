import { describe, expect, it } from 'vitest';
import type { GitRepositoryDto, GitStatusDto } from '@/lib/contracts-git';
import { NO_FILTERS, filterRows, sortRows, statusWindow, treeState, type GitRow } from './table';

const status = (over: Partial<GitStatusDto> = {}): GitStatusDto => ({ repoId: 'r', mode: 'commands', ahead: 0, behind: 0, changes: [], changesTruncated: false, probable: false, ...over });

function row(id: string, server: string, path: string, s: GitRow['status'], over: Partial<GitRepositoryDto> = {}, groupId?: string): GitRow {
  return {
    repo: { id, serverId: server, access: 'sftp', path, name: path.split('/').at(-1) ?? path, mode: 'commands', detectedAt: '2026-11-01T00:00:00Z', pinned: false, ...over },
    server: { id: server, name: server, identity: undefined, ...(groupId ? { groupId } : {}) },
    status: s,
  };
}

const rows: GitRow[] = [
  row('a', 'web-01', '/var/www/shop', { kind: 'ok', status: status({ branch: 'main', changes: [{ path: 'x', kind: 'modified', staged: false }, { path: 'y', kind: 'untracked', staged: false }] }) }, {}, 'g1'),
  row('b', 'web-01', '/srv/api', { kind: 'ok', status: status({ branch: 'develop', ahead: 2, behind: 1 }) }, {}, 'g1'),
  row('c', 'hosting', '/public_html', { kind: 'loading' }, { mode: 'readOnly', access: 'ftp' }),
  row('d', 'crm', '/opt/crm', { kind: 'error', message: 'sin conexión' }),
];

describe('git table', () => {
  it('summarises the working tree from the status', () => {
    expect(treeState(status())).toEqual({ clean: true, modified: 0, untracked: 0 });
    const a = rows[0]?.status;
    if (a?.kind !== 'ok') throw new Error('status');
    expect(treeState(a.status)).toEqual({ clean: false, modified: 1, untracked: 1 });
  });

  it('filters by server, group, mode, changes and search (path or branch)', () => {
    const ids = (f: Partial<typeof NO_FILTERS>) => filterRows(rows, { ...NO_FILTERS, ...f }).map((r) => r.repo.id);
    expect(ids({})).toEqual(['a', 'b', 'c', 'd']);
    expect(ids({ serverIds: ['web-01'] })).toEqual(['a', 'b']);
    expect(ids({ groupIds: ['ungrouped'] })).toEqual(['c', 'd']);
    expect(ids({ modes: ['readOnly'] })).toEqual(['c']);
    expect(ids({ changesOnly: true })).toEqual(['a']);
    expect(ids({ search: 'develop' })).toEqual(['b']);
    expect(ids({ search: 'PUBLIC' })).toEqual(['c']);
  });

  it('sorts by column, the rows without state last', () => {
    expect(sortRows(rows, { key: 'server', desc: false }).map((r) => r.repo.id)).toEqual(['d', 'c', 'b', 'a']);
    expect(sortRows(rows, { key: 'sync', desc: true }).map((r) => r.repo.id)).toEqual(['b', 'a', 'd', 'c']);
    expect(sortRows(rows, { key: 'tree', desc: false }).map((r) => r.repo.id).slice(0, 2)).toEqual(['b', 'a']);
  });

  it('lets at most four live statuses run at once', () => {
    expect(statusWindow(0, 10)).toBe(4);
    expect(statusWindow(3, 10)).toBe(7);
    expect(statusWindow(9, 10)).toBe(10);
  });
});
