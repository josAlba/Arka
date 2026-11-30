import { describe, expect, it } from 'vitest';
import type { ImportItemDto, ImportPreviewDto } from '@/lib/contracts-ops';
import {
  applyToAll,
  destinationState,
  closure,
  decisionList,
  effectiveAction,
  groupState,
  importChangesSomething,
  isDestinationForced,
  isEmpty,
  toggleDestination,
  type TreeDestination,
  passwordIssue,
  preselect,
  selectAll,
  selectNone,
  serverState,
  sortItems,
  toggleGroup,
  togglePlan,
  toggleServer,
  toRequest,
  type TreeGroup,
} from './config';

const tree: TreeGroup[] = [
  {
    id: 'g1',
    name: 'Producción',
    servers: [
      { id: 's1', name: 'web-01', host: '10.0.0.1', tasks: [{ id: 'p1', name: 'shop' }, { id: 'p2', name: 'www' }] },
      { id: 's2', name: 'api-02', host: '10.0.0.2', tasks: [{ id: 'p3', name: 'api' }] },
    ],
  },
  { id: null, name: 'Sin grupo', servers: [{ id: 's3', name: 'nas', host: 'nas.local', tasks: [] }] },
];

const dests: TreeDestination[] = [
  { id: 'd-usb', name: 'Pendrive', planIds: ['p1', 'p2'] },
  { id: 'd-free', name: 'Disco libre', planIds: [] },
];

describe('export destinations', () => {
  it('a destination no task uses can be picked by hand and counts', () => {
    const sel = toggleDestination(selectNone(), 'd-free', true);
    expect(isEmpty(sel, tree, dests)).toBe(false);
    expect(closure(sel, tree, dests).destinations).toBe(1);
    expect(toRequest(sel, tree, dests).destinationIds).toEqual(['d-free']);
  });

  it('a destination of a selected task is forced and not sent as picked', () => {
    let sel = toggleDestination(selectNone(), 'd-usb', true);
    sel = togglePlan(sel, 'p1', true);
    expect(isDestinationForced(sel, dests[0] as TreeDestination)).toBe(true);
    expect(destinationState(sel, dests[0] as TreeDestination)).toBe(true);
    expect(toRequest(sel, tree, dests).destinationIds).toEqual([]);
    expect(closure(sel, tree, dests).destinations).toBe(1);
    sel = togglePlan(sel, 'p1', false);
    expect(isDestinationForced(sel, dests[0] as TreeDestination)).toBe(false);
  });

  it('"everything" includes every destination', () => {
    expect(toRequest(selectAll(tree, dests), tree, dests).all).toBe(true);
    expect(toRequest(toggleDestination(selectAll(tree, dests), 'd-free', false), tree, dests).all).toBe(false);
  });
});

describe('export selection', () => {
  it('selects everything, nothing, or a preselected group / server with what is below', () => {
    expect(toRequest(selectAll(tree), tree).all).toBe(true);
    expect(isEmpty(selectNone(), tree)).toBe(true);
    const group = preselect(tree, { groupIds: ['g1'] });
    expect([...group.plans].sort()).toEqual(['p1', 'p2', 'p3']);
    expect(group.settings).toBe(false);
    const server = preselect(tree, { serverIds: ['s2'] });
    expect([...server.servers]).toEqual(['s2']);
    expect([...server.plans]).toEqual(['p3']);
    expect([...server.groups]).toEqual(['g1']);
    expect(toRequest(server, tree).all).toBe(false);
  });

  it('a task brings its server and a server its group', () => {
    const sel = togglePlan(selectNone(), 'p2', true);
    expect(closure(sel, tree)).toEqual({ groups: 1, servers: 1, tasks: 1, destinations: 0 });
    expect(groupState(sel, tree[0] as TreeGroup)).toBe('mixed');
    const first = tree[0] as TreeGroup;
    expect(serverState(sel, first.servers[0] as TreeGroup['servers'][number])).toBe('mixed');
  });

  it('toggles a group and a server with their children', () => {
    const g = tree[0] as TreeGroup;
    let sel = toggleGroup(selectNone(), g, true);
    expect(groupState(sel, g)).toBe(true);
    sel = toggleServer(sel, g, g.servers[0] as TreeGroup['servers'][number], false);
    expect(sel.plans.has('p1')).toBe(false);
    expect(sel.groups.has('g1')).toBe(true);
    sel = toggleServer(sel, g, g.servers[1] as TreeGroup['servers'][number], false);
    expect(sel.groups.has('g1')).toBe(false);
    expect(groupState(sel, g)).toBe(false);
  });

  it('validates the export password', () => {
    // The policy of the destinations: 12 characters and strength 3.
    expect(passwordIssue('short', 'short')).toBe('weak');
    expect(passwordIssue('long enough', 'long enough')).toBe('weak');
    expect(passwordIssue('correct horse', 'correct horse')).toBe('weak');
    expect(passwordIssue('abababababababab', 'abababababababab')).toBe('weak');
    expect(passwordIssue('Tr0mbón-azul-42', 'different')).toBe('mismatch');
    expect(passwordIssue('Tr0mbón-azul-42', 'Tr0mbón-azul-42')).toBeNull();
    expect(passwordIssue('correct horse battery', 'correct horse battery')).toBeNull();
  });
});

describe('import decisions', () => {
  const item = (key: string, status: ImportItemDto['status'], kind: ImportItemDto['kind'] = 'server'): ImportItemDto => ({
    key,
    kind,
    name: key,
    parent: null,
    status,
    existing: status === 'conflict' ? key : null,
    reason: status === 'invalid' ? 'bad' : null,
    secrets: 0,
  });
  const items = [item('task:t', 'conflict', 'task'), item('server:a', 'new'), item('server:b', 'conflict'), item('server:c', 'invalid'), item('settings', 'conflict', 'settings'), item('group:g', 'new', 'group')];
  const preview: ImportPreviewDto = { formatVersion: 1, exportedAt: null, appVersion: null, encrypted: false, needsPassword: false, items, counts: { new: 2, conflicts: 3, invalid: 1 } };

  it('new items are created, invalid ones skipped and conflicts follow the decision', () => {
    expect(effectiveAction(items[1] as ImportItemDto, {}, 'skip')).toBe('create');
    expect(effectiveAction(items[3] as ImportItemDto, {}, 'replace')).toBe('skip');
    expect(effectiveAction(items[2] as ImportItemDto, {}, 'copy')).toBe('copy');
    expect(effectiveAction(items[2] as ImportItemDto, { 'server:b': 'replace' }, 'copy')).toBe('replace');
    expect(effectiveAction(items[4] as ImportItemDto, {}, 'copy')).toBe('replace');
  });

  it('"aplicar a todos" sets every conflict and only conflicts are sent', () => {
    const all = applyToAll(items, 'copy');
    expect(all).toEqual({ 'task:t': 'copy', 'server:b': 'copy', settings: 'replace' });
    expect(decisionList(items, { ...all, 'server:a': 'skip' })).toEqual([
      { key: 'task:t', action: 'copy' },
      { key: 'server:b', action: 'copy' },
      { key: 'settings', action: 'replace' },
    ]);
  });

  it('knows when nothing would change and orders the list', () => {
    const conflictsOnly: ImportPreviewDto = { ...preview, items: [item('server:b', 'conflict')] };
    expect(importChangesSomething(conflictsOnly, {}, 'skip')).toBe(false);
    expect(importChangesSomething(conflictsOnly, {}, 'replace')).toBe(true);
    expect(sortItems(items).map((i) => i.kind)).toEqual(['group', 'server', 'server', 'server', 'task', 'settings']);
  });
});
