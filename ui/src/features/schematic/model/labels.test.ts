import { describe, expect, it } from 'vitest';
import type { ResourceNodeDto } from '@/lib/contracts';
import { engineLabel } from './labels';

// `as`: engineLabel only reads `kind`, `engine` and `engineVersion`; the rest is irrelevant here.
const resource = (over: Partial<ResourceNodeDto>): ResourceNodeDto => ({ ...({} as ResourceNodeDto), kind: 'database', ...over });

describe('engineLabel', () => {
  it('names the engine and its version', () => {
    expect(engineLabel(resource({ engine: 'mysql', engineVersion: '8.4' }), 'MySQL')).toBe('MySQL 8.4');
    expect(engineLabel(resource({ engine: 'mysql', engineVersion: 'MariaDB 11.4' }), 'MySQL')).toBe('MariaDB 11.4');
    expect(engineLabel(resource({ kind: 'files' }), 'SFTP')).toBe('SFTP');
  });

  it('a SQLite file is named SQLite, not after the access that reaches it', () => {
    expect(engineLabel(resource({ engine: 'sqlite', engineVersion: '3.46.0' }), 'SFTP')).toBe('SQLite 3.46.0');
    expect(engineLabel(resource({ engine: 'sqlite' }), 'Local')).toBe('SQLite');
  });
});
