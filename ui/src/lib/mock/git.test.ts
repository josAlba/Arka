import { describe, expect, it } from 'vitest';
import { layoutLanes } from '@/features/git/model/lanes';
import { createMockBackend } from './index';

function mock() {
  return createMockBackend({ autoStart: false, engine: { latencyMs: 0 } });
}

describe('mock git', () => {
  it('knows the repositories and capabilities of the story', async () => {
    const m = mock();
    const all = await m.listGitRepositories();
    expect(all.repositories.map((r) => r.path)).toEqual(['/srv/legacy-app', '/var/www/shop']);
    expect(all.repositories.find((r) => r.name === 'legacy-app')?.mode).toBe('readOnly');
    const web = await m.listGitRepositories('srv-web-01');
    expect(web.capabilities[0]).toMatchObject({ canExec: true, gitVersion: '2.43.0' });
    const found = await m.detectGitRepositories('srv-web-01');
    expect(found.added).toBe(1);
    expect(found.roots).toContain('/var/www');
    expect((await m.detectGitRepositories('srv-web-01')).added).toBe(0);
    await expect(m.addGitRepository('srv-web-01', '/tmp/x')).rejects.toThrow('not_found');
    expect(await m.addGitRepository('srv-web-01', '/var/www/shop/src')).toBe('repo-web-01-shop');
    m.stop();
  });

  it('serves a graph the lanes can draw: children before parents, merges and tags', async () => {
    const m = mock();
    const page = await m.getGitGraph('repo-web-01-shop', 0, 1000);
    const index = new Map(page.commits.map((c, i) => [c.id, i]));
    for (const [i, c] of page.commits.entries()) for (const p of c.parents) expect(index.get(p) ?? Infinity).toBeGreaterThan(i);
    expect(page.commits.some((c) => c.parents.length === 2)).toBe(true);
    expect(page.refs.some((r) => r.kind === 'tag')).toBe(true);
    const { width } = layoutLanes(page.commits);
    expect(width).toBeGreaterThan(1);
    expect(width).toBeLessThan(8);
    const first = await m.getGitGraph('repo-web-01-shop', 0, 10);
    expect(first.hasMore).toBe(true);
    const next = await m.getGitGraph('repo-web-01-shop', 10, 10);
    expect(next.commits[0]?.id).toBe(page.commits[10]?.id);
    m.stop();
  });

  it('fetch, pull, a confirmed reset with its safety copy, and read-only refusals', async () => {
    const m = mock();
    const repo = 'repo-web-01-shop';
    expect((await m.getGitStatus(repo)).behind).toBe(0);
    await m.runGitOperation(repo, { kind: 'fetch' }, undefined, true);
    expect((await m.getGitStatus(repo)).behind).toBe(2);
    const pull = await m.previewGitOperation(repo, { kind: 'pull', strategy: 'ffOnly' });
    expect(pull.destructive).toBe(false);
    expect(pull.impact.incoming).toBe(2);
    const pulled = await m.runGitOperation(repo, { kind: 'pull', strategy: 'ffOnly' }, undefined, true);
    expect(pulled.from).not.toBe(pulled.to);
    expect((await m.getGitStatus(repo)).behind).toBe(0);

    const tag = (await m.getGitGraph(repo)).refs.find((r) => r.name === 'v1.1.0');
    const reset = { kind: 'resetHard', to: tag?.target ?? '' } as const;
    const preview = await m.previewGitOperation(repo, reset);
    expect(preview.destructive).toBe(true);
    expect(preview.confirmationWord).toBe('main');
    expect(preview.safety.kind).toBe('backup');
    expect(preview.impact.lostCommitsTotal).toBeGreaterThan(0);
    await expect(m.runGitOperation(repo, reset, 'master', true)).rejects.toThrow('git_not_confirmed');
    const done = await m.runGitOperation(repo, reset, 'main', true);
    expect(done.safety.kind).toBe('backup');
    expect((await m.getGitStatus(repo)).head?.id).toBe(tag?.target);
    await expect(m.previewGitOperation(repo, { kind: 'checkout', branch: '--orphan' })).rejects.toThrow('invalid_input');

    await expect(m.runGitOperation('repo-legacy-legacy-app', { kind: 'fetch' }, undefined, true)).rejects.toThrow('git_read_only');
    const ro = await m.getGitStatus('repo-legacy-legacy-app');
    expect(ro.probable).toBe(true);
    expect((await m.getGitCommit('repo-legacy-legacy-app', ro.head?.id ?? '')).filesAvailable).toBe(false);
    m.stop();
  });

  it('one operation at a time per repository', async () => {
    // A real latency: the first fetch is still running when the second arrives.
    const m = createMockBackend({ autoStart: false, engine: { latencyMs: 20 } });
    const first = m.runGitOperation('repo-web-01-shop', { kind: 'fetch' }, undefined, true);
    await new Promise((r) => setTimeout(r, 5));
    await expect(m.runGitOperation('repo-web-01-shop', { kind: 'fetch' }, undefined, true)).rejects.toThrow('git_busy');
    await first;
    await expect(m.runGitOperation('repo-web-01-shop', { kind: 'fetch' }, undefined, true)).resolves.toBeDefined();
    m.stop();
  });
});
