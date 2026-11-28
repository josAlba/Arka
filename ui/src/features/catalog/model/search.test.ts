import { describe, expect, it } from 'vitest';
import { buildSearch, globIsValid, SEARCH_LIMIT } from './search';

describe('file search request', () => {
  it('validates the braces of a glob', () => {
    expect(globIsValid('**/*.{php,js}')).toBe(true);
    expect(globIsValid('*.{php')).toBe(false);
    expect(globIsValid('a}b{')).toBe(false);
  });
  it('waits for two characters of text, or a valid pattern', () => {
    expect(buildSearch(' ', 'text', 'all', {})).toBeNull();
    expect(buildSearch('c', 'text', 'all', {})).toBeNull();
    expect(buildSearch('*', 'glob', 'all', {})).toEqual({ glob: '*', limit: SEARCH_LIMIT });
    expect(buildSearch('{a', 'glob', 'all', {})).toBeNull();
  });
  it('scopes to the task or the server it was opened from', () => {
    const ctx = { planId: 'p', serverId: 's' };
    expect(buildSearch(' config.php ', 'text', 'plan', ctx)).toEqual({ query: 'config.php', planId: 'p', limit: SEARCH_LIMIT });
    expect(buildSearch('config.php', 'text', 'server', ctx)).toEqual({ query: 'config.php', serverId: 's', limit: SEARCH_LIMIT });
    expect(buildSearch('config.php', 'text', 'all', ctx)).toEqual({ query: 'config.php', limit: SEARCH_LIMIT });
    expect(buildSearch('config.php', 'text', 'plan', {})).toEqual({ query: 'config.php', limit: SEARCH_LIMIT });
  });
});
